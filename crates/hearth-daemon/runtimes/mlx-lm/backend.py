"""Runs a model with mlx-lm. See `driver.py`."""

import mlx.core as mx
import mlx.nn as nn
from mlx_lm.generate import BatchGenerator
from mlx_lm.models.cache import make_prompt_cache
from mlx_lm.utils import load_model

# Tokens to score at once. Each one takes a row as long as the vocabulary.
CHUNK = 256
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
    def generate(self, prompts, limit, temperature, numbers):
        """Return the tokens of each text, without the one that ended it. `numbers` gives
        those that choose the tokens of a text."""
        generator = BatchGenerator(self.model, stop_tokens=[[token] for token in self.stops])
        limits = [limit] * len(prompts)
        samplers = [self.sampler(temperature, numbers(place)) for place in range(len(prompts))]
        texts = {uid: [] for uid in generator.insert(prompts, limits, samplers=samplers)}
        with generator.stats():
            while responses := generator.next_generated():
                for response in responses:
                    if response.finish_reason != "stop":
                        texts[response.uid].append(response.token)
        generator.close()
        return list(texts.values())

    def sampler(self, temperature, numbers):
        """Chooses the tokens of one text, one with each call."""
        if temperature == 0:
            return lambda logs: mx.argmax(logs, axis=-1)

        def choose(logs):
            chances = self.one_end(mx.softmax(logs.astype(mx.float32) / temperature, axis=-1))
            sums = mx.cumsum(chances, axis=-1)
            reached = mx.where(sums >= next(numbers) * sums[:, -1:], 2, sums)
            return mx.argmax(mx.where(chances > UNLIKELY, reached, 0), axis=-1)

        return choose


class Scorer(Model):
    def __init__(self, path, stops, memory_bytes):
        super().__init__(path, stops, memory_bytes)
        # In bfloat16, rounding alone can change a score by more than 1. MLX
        # computes everything in float32 that depends on a float32 value.
        for module in self.model.modules():
            if isinstance(module, (nn.Embedding, nn.QuantizedEmbedding)):
                module.set_dtype(mx.float32)

    def vocabulary(self):
        # Nothing is evaluated here, but the shape is known.
        return self.model(mx.array([[0]])).shape[-1]

    def compare(self, prompt, tokens, stopped, temperature, options):
        """For each token, and for stopping if the model did, return how likely the model
        was to choose it, and how likely to choose one of `options`. Then compare how
        likely the text is at 4/3 and at 4/5 of the temperature with how likely it is at
        the temperature itself. The last two are logarithms."""
        stops = mx.array(self.stops)
        first = len(prompt) - 1  # Its output predicts the first token of the text.
        inputs = (prompt + tokens)[: first + len(tokens) + stopped]
        cache = make_prompt_cache(self.model)
        chosen, repeated, hotter, colder = [], [], 0.0, 0.0
        for start in range(0, len(inputs), CHUNK):
            logits = self.model(mx.array(inputs[start : start + CHUNK])[None], cache=cache)[0]
            logits = logits[max(first - start, 0) :].astype(mx.float32)
            if not len(logits):
                mx.eval([layer.state for layer in cache])
                continue
            logs = logits / temperature
            logs -= mx.logsumexp(logs, axis=-1, keepdims=True)
            begin = max(start - first, 0)
            wanted = enumerate(options[begin : begin + len(logs)])
            wanted = [(row, option) for row, found in wanted for option in found]
            rows, columns = mx.array(wanted, dtype=mx.int32).reshape(-1, 2).T
            each = mx.exp(logs[rows, columns])
            repeated += mx.zeros(len(logs)).at[rows].add(each).tolist()
            taken = mx.array(tokens[begin : begin + len(logs)], dtype=mx.int32)
            found = mx.take_along_axis(logs[: len(taken)], taken[:, None], axis=-1)
            chosen += mx.exp(found[:, 0]).tolist()
            found = found.sum()
            hotter += (-0.25 * found - mx.logsumexp(0.75 * logs, axis=-1).sum()).item()
            colder += (0.25 * found - mx.logsumexp(1.25 * logs, axis=-1).sum()).item()
            if len(taken) < len(logs):  # The model stopped here, with any of these.
                last = logs[-1, stops]
                chosen.append(mx.exp(mx.logsumexp(last)).item())
                hotter += (mx.logsumexp(0.75 * last) - mx.logsumexp(last)).item()
                colder += (mx.logsumexp(1.25 * last) - mx.logsumexp(last)).item()
        # MLX keeps what it no longer needs, and soon that is most of the memory.
        mx.clear_cache()
        return chosen, repeated, hotter, colder
