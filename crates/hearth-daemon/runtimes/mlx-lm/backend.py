"""Runs a model with mlx-lm. See `driver.py`."""

import mlx.core as mx
import mlx.nn as nn
from mlx_lm.generate import BatchGenerator
from mlx_lm.models.cache import make_prompt_cache
from mlx_lm.utils import load_model

# Tokens of a long text to read at once. The numbers of those that are scored take a row
# as long as the vocabulary, so half as many of them are computed together.
CHUNK = 1024
# Tokens that are less likely than this are never written. In float32, a sum of so many
# small numbers is not exact enough to give them their share.
UNLIKELY = 1e-9


class Model:
    def __init__(self, path, stops, memory_bytes):
        # The GPU shares its memory with the system, and MLX takes what it needs.
        self.model, _ = load_model(path, trust_remote_code=False)
        self.stops = stops

    def one_end(self, probabilities):
        """Give the first of the tokens that end a text the probability of them all."""
        if not self.stops:
            return probabilities
        ends = probabilities[:, mx.array(self.stops)].sum(axis=-1)
        probabilities[:, mx.array(self.stops)] = 0
        probabilities[:, self.stops[0]] = ends
        return probabilities


class Generator(Model):
    def __init__(self, path, stops, memory_bytes):
        super().__init__(path, stops, memory_bytes)
        # In bfloat16, some texts come out so inexact that they can look like copies.
        # float16 takes as much time and memory and is far more exact.
        self.model.set_dtype(mx.float16)

    def generate(self, prompts, limit, temperature, numbers):
        """Return the tokens of each text, without the one that ended it. `numbers` gives
        those that choose the tokens of a text."""
        texts = self.write(prompts, limit, temperature, numbers)
        if texts is None:
            compute_in_float32(self.model)
            texts = self.write(prompts, limit, temperature, numbers)
        return texts

    def write(self, prompts, limit, temperature, numbers):
        """Return the texts, or `None` if a number did not fit. The largest in float16 is
        65,504, and what is computed from a larger one is not a number."""
        generator = BatchGenerator(self.model, stop_tokens=[[token] for token in self.stops])
        limits = [limit] * len(prompts)
        samplers = [self.sampler(temperature, numbers(place)) for place in range(len(prompts))]
        texts = {uid: [] for uid in generator.insert(prompts, limits, samplers=samplers)}
        fits = True
        with generator.stats():
            while fits and (responses := generator.next_generated()):
                for response in responses:
                    if response.finish_reason != "stop":
                        texts[response.uid].append(response.token)
                    if response.token == 0:  # What `sampler` returns in this case.
                        fits = fits and not mx.isnan(response.logprobs).any().item()
        generator.close()
        return list(texts.values()) if fits else None

    def sampler(self, temperature, numbers):
        """Chooses the tokens of one text, one with each call."""

        def choose(logs):
            if temperature == 0:
                return mx.argmax(logs, axis=-1)
            chances = self.one_end(mx.softmax(logs.astype(mx.float32) / temperature, axis=-1))
            sums = mx.cumsum(chances, axis=-1)
            reached = mx.where(sums >= next(numbers) * sums[:, -1:], 2, sums)
            return mx.argmax(mx.where(chances > UNLIKELY, reached, 0), axis=-1)

        return lambda logs: mx.where(mx.isnan(logs).any(axis=-1), 0, choose(logs))


class Scorer(Model):
    def __init__(self, path, stops, memory_bytes):
        super().__init__(path, stops, memory_bytes)
        # In bfloat16, rounding alone can change a score by more than 1.
        compute_in_float32(self.model)

    def vocabulary(self):
        # Nothing is evaluated here, but the shape is known.
        return self.model(mx.array([[0]])).shape[-1]

    def compare(self, texts, temperature):
        """Each text is a prompt and the tokens after it. For each of these, find how likely
        the model was to choose one below it, the token itself, and one above it. Then
        compare how likely the text is at 4/3 and at 4/5 of the temperature with how likely
        it is at the temperature itself. The last two are logarithms."""
        rows = [prompt + tokens[:-1] for prompt, tokens in texts]
        longest = max(map(len, rows))
        # No token looks at later ones, so it does not matter what fills up the rows.
        ids = mx.array([row + [0] * (longest - len(row)) for row in rows])
        cache = make_prompt_cache(self.model)
        found = [[] for _ in texts]
        for start in range(0, longest, CHUNK):
            states = self.model.model(ids[:, start : start + CHUNK], cache=cache)
            mx.eval(states, [layer.state for layer in cache])
            # The output for a token predicts the next one.
            places = [
                (n, place - start, texts[n][1][place - len(texts[n][0]) + 1])
                for n, row in enumerate(rows)
                for place in range(max(start, len(texts[n][0]) - 1), min(start + CHUNK, len(row)))
            ]
            for first in range(0, len(places), CHUNK // 2):
                of, at, chosen = map(mx.array, zip(*places[first : first + CHUNK // 2]))
                for n, line in zip(of.tolist(), self.look(states[of, at], chosen, temperature)):
                    found[n].append(line)
        # MLX keeps what it no longer needs, and soon that is most of the memory.
        mx.clear_cache()
        for lines in found:
            below, itself, above, hotter, colder = zip(*lines)
            yield below, itself, above, sum(hotter), sum(colder)

    def look(self, states, chosen, temperature):
        """The five numbers of `compare`, for each of some tokens."""
        tied = self.model.args.tie_word_embeddings
        logits = (self.model.model.embed_tokens.as_linear if tied else self.model.lm_head)(states)
        logs = logits.astype(mx.float32) / temperature
        logs -= mx.logsumexp(logs, axis=-1, keepdims=True)
        chosen = chosen[:, None]
        itself = mx.take_along_axis(logs, chosen, axis=-1)[:, 0]
        hotter, colder = 0.75 * itself, 1.25 * itself
        if self.stops:  # Where a text ended, any of these may have ended it.
            stops = mx.array(self.stops)
            ended, ends = (chosen == stops).any(axis=-1), logs[:, stops]
            itself = mx.where(ended, mx.logsumexp(ends, axis=-1), itself)
            hotter = mx.where(ended, mx.logsumexp(0.75 * ends, axis=-1), hotter)
            colder = mx.where(ended, mx.logsumexp(1.25 * ends, axis=-1), colder)
        hotter -= itself + mx.logsumexp(0.75 * logs, axis=-1)
        colder -= itself + mx.logsumexp(1.25 * logs, axis=-1)
        chances, order = self.one_end(mx.exp(logs)), mx.arange(logs.shape[-1])
        below = (chances * (order < chosen)).sum(axis=-1)
        above = (chances * (order > chosen)).sum(axis=-1)
        itself = mx.take_along_axis(chances, chosen, axis=-1)[:, 0]
        return mx.stack([below, itself, above, hotter, colder], axis=-1).tolist()


def compute_in_float32(model):
    """MLX computes everything in float32 that depends on a float32 value."""
    for module in model.modules():
        if isinstance(module, (nn.Embedding, nn.QuantizedEmbedding)):
            module.set_dtype(mx.float32)
