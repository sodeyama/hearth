"""Write the completions of one shard (RFC-0003), or score those of another worker
(RFC-0006).

Reads one JSON request from the first line of stdin and writes one JSON object
per completion to stdout, in the order of the prompts. hearthd keeps stdin open
until it has what it needs, so a closed stdin means that hearthd is gone.

Everything about text is decided here, because runtimes that turn the same
question into different tokens would find each other's honest work suspicious.
Each runtime adds a module `backend`, which only runs the model.
"""

import json
import os
import random
import sys
import threading
from datetime import datetime
from functools import partial
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))  # `python -I` leaves it out.

from transformers import AutoTokenizer
from transformers.utils import chat_template_utils

# What all backends are known to compute alike (RFC-0007 §5). They read some other
# models differently, and would then take honest text for foreign.
MODEL_TYPES = {"llama", "qwen2", "qwen3"}
ROPE_TYPES = {"default", "llama3"}

# How many bytes of a text have to occur again before it can be a copy.
CONTEXT = 10
# Follows on every text. No character has this byte.
END = b"\xff"
# Smallest probability to divide by. The model never chooses anything less likely,
# and `float32` would soon round it to 0.
RAREST = 1e-30


class FixedClock(datetime):
    """Chat templates that print today's date must not depend on the day."""

    @classmethod
    def now(cls, tz=None):
        return cls(2026, 1, 1, tzinfo=tz)


def exit_with_parent():
    while os.read(0, 4096):
        pass
    os._exit(1)


def encode(tokenizer, prompt):
    if not tokenizer.chat_template:
        return tokenizer.encode(prompt)
    message = {"role": "user", "content": prompt}
    return tokenizer.apply_chat_template(
        [message], add_generation_prompt=True, return_dict=False
    )


def decode(tokenizer, tokens):
    return tokenizer.decode(tokens, clean_up_tokenization_spaces=False)


def split(tokenizer, text):
    """The usual tokens for a text. A model may write the same text with others."""
    return tokenizer.encode(text, add_special_tokens=False)


def spelling(tokenizer):
    """A function that gives the bytes of a token. They need not be text, because a
    character can be spread over several tokens. A few tokens stand for nothing."""
    # Tokenizers write bytes as visible characters, in one of two ways.
    visible = [*range(33, 127), *range(161, 173), *range(174, 256)]
    hidden = [byte for byte in range(256) if byte not in visible]
    letters = {chr(byte): bytes([byte]) for byte in visible}
    letters |= {chr(256 + n): bytes([byte]) for n, byte in enumerate(hidden)}
    lettered = letters.keys() <= tokenizer.get_vocab().keys()
    numbers = {f"<0x{byte:02X}>": bytes([byte]) for byte in range(256)}
    added = tokenizer.added_tokens_decoder

    def spell(token):
        name = tokenizer.convert_ids_to_tokens(token) or ""
        if token in added:
            return name.encode()
        if lettered:
            return b"".join(letters.get(letter) or letter.encode() for letter in name)
        return numbers.get(name) or name.replace("\u2581", " ").encode()

    return spell


class Shard:
    """The texts of a shard so far, to see whether the next one repeats them."""

    def __init__(self, tokenizer, vocabulary, stops):
        spell = spelling(tokenizer)
        self.names = [b"" if n in stops else spell(n) for n in range(vocabulary)]
        self.tokens = {END: list(stops)}
        for token, name in enumerate(self.names):
            if token not in stops and name != END:
                self.tokens.setdefault(name, []).append(token)
        self.silent = self.tokens.pop(b"", [])
        self.beginnings = {name[:n] for name in self.tokens for n in range(1, len(name) + 1)}
        self.said = bytearray()
        self.last = {}  # Where each context ended the last time.
        self.next = {}  # Which tokens followed on it, and how often.

    def add(self, tokens):
        """Add a text. For each of its tokens, return what two copyists would have done.
        The first writes what followed on the same context before: how often was it this
        token? The second reads on where it found that context the last time: with which
        tokens could the model have repeated it? None if there is nothing to repeat."""
        start, place, copyists = len(self.said), None, []
        for token in tokens:
            here = len(self.said)
            context = bytes(self.said[max(start, here - CONTEXT) :])
            last, self.last[context] = self.last.get(context), here
            # A copyist reads on, and looks for another place only when it is lost.
            place = last if place is None else place
            options = [] if place is None else self.continuing(place)
            copyists.append((self.share(context, token), options))
            name = self.names[token]
            place = place + len(name) if token in options else None
            self.said += name
        self.said += END
        return copyists

    def share(self, context, token):
        """How often this token followed on a context, of all the times that any did."""
        if context not in self.next:
            self.next[context] = token
            return None
        times = self.next[context]
        if not isinstance(times, dict):  # One for each context would be too much.
            times = self.next[context] = {times: 1, None: 1}
        share = times.get(token, 0) / times[None]
        times[token] = times.get(token, 0) + 1
        times[None] += 1
        return share

    def continuing(self, place):
        """All tokens that go on like the text does at a place. However somebody cuts a
        copy into tokens, the next one is among them. So are those that stand for
        nothing, which would otherwise be a way to get past the place."""
        found, end = [], place + 1
        while end <= len(self.said) and (name := bytes(self.said[place:end])) in self.beginnings:
            found += self.tokens.get(name, [])
            end += 1
        return found and found + self.silent


def numbers(seed, place):
    """The random numbers that choose the tokens of one completion in a shard, one after
    the other. They are more than 0 and at most 1. All of them are multiples of 2^-24, so
    they are the same in `float32`."""
    rng = random.Random(f"{seed} {place}")  # Hashed, unlike an integer.
    while True:
        yield (int(rng.random() * 2**24) + 1) / 2**24


def stop_tokens(tokenizer, path):
    """The tokens that end a text. The generation settings of a model take
    precedence over its configuration."""
    found = None
    for name in ("generation_config.json", "config.json"):
        if not found and (path / name).exists():
            found = json.loads((path / name).read_text("utf-8")).get("eos_token_id")
    found = [found] if isinstance(found, int) else found or []
    return sorted({*found, tokenizer.eos_token_id} - {None})


def check_design(path):
    config = json.loads((path / "config.json").read_text("utf-8"))
    rope = config.get("rope_parameters") or config.get("rope_scaling") or {}
    rope_type = rope.get("rope_type") or rope.get("type") or "default"
    model_type = config.get("model_type")
    if model_type not in MODEL_TYPES or rope_type not in ROPE_TYPES:
        sys.exit(f"cannot score text of a {model_type} model with {rope_type} positions")


def generate(model, tokenizer, prompts, request):
    limit = request["max_tokens"]
    numbers_of = partial(numbers, request["seed"])
    texts = model.generate(prompts, limit, request["temperature"], numbers_of)
    for tokens in texts:
        finish_reason = "length" if len(tokens) >= limit else "stop"
        completion = {"text": decode(tokenizer, tokens), "finish_reason": finish_reason}
        if split(tokenizer, completion["text"]) != tokens:
            completion["tokens"] = tokens
        yield completion


def score(model, tokenizer, prompts, request):
    """Report how likely each text is, or None if the model cannot have written it.
    Every text needs an answer in reasonable time. Otherwise a worker could avoid an
    audit by handing in something that nobody can score."""
    limit = request["max_tokens"]
    longest = limit * max(map(len, tokenizer.get_vocab()))
    vocabulary = model.vocabulary()
    shard = Shard(tokenizer, vocabulary, model.stops)
    for prompt, completion in zip(prompts, request["completions"], strict=True):
        text, tokens = completion["text"], completion.get("tokens")
        stopped = completion["finish_reason"] == "stop"
        # Splitting a huge text into tokens could outlast the lease.
        if len(text) > longest or (stopped and not model.stops):
            yield None
            continue
        if tokens is None:
            tokens = split(tokenizer, text)
        # The limit ends a text when it is reached, and not before or after.
        fits_limit = len(tokens) < limit if stopped else len(tokens) == limit
        if (
            not fits_limit
            or max(tokens, default=0) >= vocabulary
            or not set(tokens).isdisjoint(model.stops)
            or decode(tokenizer, tokens) != text
        ):
            yield None
            continue
        # Which of several tokens ended the text is unknown, so one stands for all.
        written = tokens + model.stops[:1] * stopped
        copyists = shard.add(written)
        chosen, repeated, hotter, colder = model.compare(
            prompt, tokens, stopped, request["temperature"], [again for _, again in copyists]
        )
        ahead = []
        for token, (share, again), alone, together in zip(written, copyists, chosen, repeated):
            read = token in again if again else None
            ahead.append([how_far_ahead(share, alone), how_far_ahead(read, together)])
        yield {"ahead": ahead, "hotter": hotter, "colder": colder}


def how_far_ahead(copyist, model):
    """How much likelier something is from a copyist than from the model, or 1 if the
    copyist has nothing to repeat and leaves it to the model."""
    return 1 if copyist is None else float(f"{copyist / max(model, RAREST):.7g}")


def main():
    # Libraries print to stdout as they please. Only results may arrive there.
    results = os.fdopen(os.dup(1), "w", encoding="utf-8")
    os.dup2(2, 1)
    request = json.loads(sys.stdin.buffer.readline())
    threading.Thread(target=exit_with_parent, daemon=True).start()
    chat_template_utils.datetime = FixedClock

    path = Path(request["model"])
    scoring = "completions" in request
    if scoring:
        check_design(path)
    tokenizer = AutoTokenizer.from_pretrained(path, trust_remote_code=False)
    prompts = [
        tokens
        for prompt in request["prompts"]
        for tokens in [encode(tokenizer, prompt)] * request["rollouts_per_prompt"]
    ]

    from backend import Generator, Scorer  # Slow, and it may print something.

    stops = stop_tokens(tokenizer, path)
    model = (Scorer if scoring else Generator)(path, stops, request["memory_bytes"])
    for result in (score if scoring else generate)(model, tokenizer, prompts, request):
        line = json.dumps(result, ensure_ascii=False, separators=(",", ":"))
        print(line, file=results, flush=True)


if __name__ == "__main__":
    main()
