"""Generate the completions of one shard (RFC-0003).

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
from mlx_lm.sample_utils import make_sampler
from mlx_lm.tokenizer_utils import load as load_tokenizer
from mlx_lm.utils import load_model
from transformers.utils import chat_template_utils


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
        print(json.dumps({"text": text, "finish_reason": finish_reason}))


if __name__ == "__main__":
    main()
