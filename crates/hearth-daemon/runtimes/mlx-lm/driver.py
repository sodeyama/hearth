"""Write the completions of one shard (RFC-0003), or score those of another worker
(RFC-0006).

Reads one JSON request from the first line of stdin and writes one JSON object
per completion to stdout, in the order of the prompts. hearthd keeps stdin open
until it has what it needs, so a closed stdin means that hearthd is gone.
"""

import json
import os
import sys
import threading
from datetime import datetime
from pathlib import Path

import mlx.core as mx
from mlx_lm.generate import batch_generate
from mlx_lm.models.cache import make_prompt_cache
from mlx_lm.sample_utils import make_sampler
from mlx_lm.tokenizer_utils import load as load_tokenizer
from mlx_lm.utils import load_model
from transformers.utils import chat_template_utils


# Tokens to score at once. Each one takes a row as long as the vocabulary.
CHUNK = 64
# Stands for the logarithm of infinity, which JSON cannot carry.
HUGE = 1e6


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
    if not tokenizer.has_chat_template:
        return tokenizer.encode(prompt)
    message = {"role": "user", "content": prompt}
    return tokenizer.apply_chat_template([message], add_generation_prompt=True)


def generate(model, tokenizer, prompts, request):
    mx.random.seed(request["seed"])
    limit = request["max_tokens"]
    result = batch_generate(
        model,
        tokenizer,
        prompts,
        max_tokens=limit,
        sampler=make_sampler(request["temperature"]),
        return_token_ids=True,
    )
    for text, tokens in zip(result.texts, result.token_ids, strict=True):
        finish_reason = "length" if len(tokens) >= limit else "stop"
        yield {"text": text, "finish_reason": finish_reason}


def score(model, tokenizer, prompts, request):
    """Every text needs an answer in reasonable time. Otherwise a worker could avoid
    an audit by handing in something that nobody can score."""
    limit = request["max_tokens"]
    longest = limit * max(map(len, tokenizer.get_vocab()))
    # Nothing is evaluated here, but the shape is known.
    vocabulary = model(mx.array([[0]])).shape[-1]
    for prompt, completion in zip(prompts, request["completions"], strict=True):
        result = {"tokens": limit + 1, "hotter": 0.0, "colder": 0.0}
        # Splitting a huge text into tokens could outlast the lease.
        if len(completion["text"]) <= longest:
            tokens = tokens_of(tokenizer, completion)
            result["tokens"] = len(tokens)
            if max(tokens, default=0) >= vocabulary:
                result["hotter"] = HUGE  # Only the tokenizer knows this token.
            elif len(tokens) <= limit:
                stopped = completion["finish_reason"] == "stop"
                hotter, colder = compare(model, tokenizer, prompt, tokens, stopped, request)
                result |= {"hotter": hotter, "colder": colder}
        yield result


def tokens_of(tokenizer, completion):
    text = completion["text"]
    if completion["finish_reason"] == "length":
        text = text.rstrip("\ufffd")  # The limit may cut a character in half.
    return tokenizer.encode(text, add_special_tokens=False)


def compare(model, tokenizer, prompt, tokens, stopped, request):
    """Compare how likely a text is at 4/3 and at 4/5 of the temperature with how
    likely it is at the temperature itself. The results are logarithms."""
    stops = mx.array(sorted(tokenizer.eos_token_ids))
    first = len(prompt) - 1  # Its output predicts the first token of the text.
    inputs = (prompt + tokens)[: first + len(tokens) + stopped]
    cache = make_prompt_cache(model)
    hotter = colder = 0.0
    for start in range(0, len(inputs), CHUNK):
        logits = model(mx.array(inputs[start : start + CHUNK])[None], cache=cache)[0]
        logits = logits[max(first - start, 0) :].astype(mx.float32)
        if not len(logits):
            mx.eval([layer.state for layer in cache])
            continue
        logs = logits / request["temperature"]
        logs -= mx.logsumexp(logs, axis=-1, keepdims=True)
        begin = max(start - first, 0)
        taken = mx.array(tokens[begin : begin + len(logs)], dtype=mx.int32)
        found = mx.take_along_axis(logs[: len(taken)], taken[:, None], axis=-1).sum()
        if len(taken) < len(logs):  # The model chose to stop here.
            found += logs[-1, stops].max()
        hotter += (-0.25 * found - mx.logsumexp(0.75 * logs, axis=-1).sum()).item()
        colder += (0.25 * found - mx.logsumexp(1.25 * logs, axis=-1).sum()).item()
    return hotter, colder


def main():
    request = json.loads(sys.stdin.buffer.readline())
    threading.Thread(target=exit_with_parent, daemon=True).start()
    chat_template_utils.datetime = FixedClock

    path = Path(request["model"])
    model, config = load_model(path, trust_remote_code=False)
    tokenizer = load_tokenizer(
        path,
        {"trust_remote_code": False},
        eos_token_ids=config.get("eos_token_id"),
    )
    prompts = [
        tokens
        for prompt in request["prompts"]
        for tokens in [encode(tokenizer, prompt)] * request["rollouts_per_prompt"]
    ]

    work = score if "completions" in request else generate
    for result in work(model, tokenizer, prompts, request):
        print(json.dumps(result))


if __name__ == "__main__":
    main()
