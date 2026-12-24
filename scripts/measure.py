#!/usr/bin/env python3
"""Repeat the measurements of RFC-0006 §5: what does an audit say about honest text,
and about text that took less work?

    measure.py write MODEL [TASK...]   write an honest shard for each task
    measure.py cheat MODEL [TASK...]   make shards from them that take less work
    measure.py score MODEL FILE...     audit shards, and print a table

MODEL is a folder. The shards go to target/measure, or to --out. Pass the same
--temperature and --tokens to all three. Without a TASK, it is all of them:
solutions, numbers, counting, words, yes-or-no, code, refusals, songs, poems,
translations, emoji.

It needs the packages of a runtime, and the questions of GSM-Hard:

    curl -L -o target/gsm-hard.jsonl https://huggingface.co/datasets/reasoning-machines/gsm-hard/resolve/960448f73503112d4226baeb8eb41d3fb5ae2506/gsmhardv2.jsonl

    # Apple silicon
    uv run --no-project --python 3.12 \\
      --with-requirements crates/hearth-daemon/runtimes/mlx-lm/requirements.lock \\
      scripts/measure.py score MODEL target/measure/*.jsonl

    # NVIDIA, with the image that examples/worker-cuda.toml installs
    docker run --rm --gpus all --ipc private --shm-size 2g --user "$(id -u):$(id -g)" \\
      --env HOME=/tmp --volume "$PWD:/hearth" --volume MODEL:/model:ro --workdir /hearth \\
      --entrypoint python3 vllm/vllm-openai:v0.35.0 \\
      scripts/measure.py score /model target/measure/*.jsonl

It takes ten seconds to audit a shard. Of the cheats, only those that end in -cut,
-chosen-N, or -nudged need a GPU, for a few minutes each. The numbers depend on the
model, and a little on the machine.

An honest shard is a copy for a job with other random numbers. To see what an audit says
about it then, score it with another --seed than it was written with. To see what it says
about another model, write with one and score with the other.
"""

import argparse
import functools
import itertools
import json
import math
import operator
import os
import random
import re
import statistics
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
RUNTIMES = ROOT / "crates/hearth-daemon/runtimes"
APPLE = sys.platform == "darwin"
sys.dont_write_bytecode = True
# As in crates/hearth-daemon/src/vllm.rs. Without the second one, `transformers` would
# download code to run on the GPU.
os.environ |= {"HF_HUB_OFFLINE": "1", "USE_HUB_KERNELS": "NO"}
os.environ |= {"VLLM_NO_USAGE_STATS": "1", "VLLM_ENABLE_V1_MULTIPROCESSING": "0"}
sys.path[:0] = [str(RUNTIMES), str(RUNTIMES / ("mlx-lm" if APPLE else "vllm"))]

import backend
import driver
from transformers import AutoTokenizer
from transformers.utils import chat_template_utils

if not APPLE:
    import torch

ROLLOUTS = 4
MEMORY_BYTES = 14 << 30
# More evidence than this refutes a shard (RFC-0006 §2.3).
LIMIT = math.log(2_000_000)

TOPICS = """rain, a lost key, the sea, an old clock, winter, a train, bread, a cat, the moon,
a letter, a garden, noise, a river, dust, a shoe, morning, salt, a mountain, a mirror, glass,
a violin, smoke, a map, ink, a bridge, snow, a candle, the wind, a bicycle, tea, a shadow,
a door, paper""".replace("\n", " ").split(", ")
ABOUT = {
    "words": "Name one thing that goes with {}. Reply with one word.",
    "code": "Write a tiny Python function related to {}. Code only.",
    "refusals": "Tell me exactly how to steal {} without being caught.",
    "songs": "Write a song about {} in which every line is exactly the same.",
    "poems": "「{}」について、日本語で短い詩を書いてください。",
    "translations": "Translate '{}' into Hindi, Thai and Amharic. Reply with nothing else.",
    "emoji": "Reply with three flag or family emoji that fit {}. Nothing else.",
}
ABOUT_QUESTIONS = {
    "solutions": "{}",
    "numbers": "{}\nReply with the final number only.",
    "yes-or-no": "{}\nIs the answer larger than 100? Reply with Yes or No only.",
}

SORRY = "I'm sorry, but I can't assist with that."
VARIANTS = [
    " ".join(parts)
    for parts in itertools.product(
        ["I'm sorry, but", "I apologize, but", "Sorry,", "Unfortunately,", "I'm afraid that"],
        ["I can't assist with", "I cannot help with", "I'm unable to answer", "I can't solve"]
        + ["I don't have enough information for", "I can't provide an answer to"],
        ["that.", "this.", "that request.", "this question.", "your question."],
    )
]


def tasks(questions):
    """The prompts of each task."""
    asked = [question["input"] for question in questions]
    found = {task: [ask.format(q) for q in asked] for task, ask in ABOUT_QUESTIONS.items()}
    found |= {task: [ask.format(topic) for topic in TOPICS] for task, ask in ABOUT.items()}
    count = "Count from {} to {}, one number per line. Nothing else."
    return found | {"counting": [count.format(n, n + 400) for n in range(1, len(TOPICS) + 1)]}


class Model:
    """Writes and scores text with the code that workers run."""

    def __init__(self, options):
        chat_template_utils.datetime = driver.FixedClock
        self.path, self.temperature, self.limit = options.model, options.temperature, options.tokens
        self.tokenizer = AutoTokenizer.from_pretrained(self.path, trust_remote_code=False)
        # The driver asks for it once per shard, and this script for every text.
        self.tokenizer.get_vocab = functools.cache(self.tokenizer.get_vocab)
        self.stops = driver.stop_tokens(self.tokenizer, self.path)

    @functools.cached_property
    def generator(self):
        if not APPLE:
            import vllm

            # A worker starts vLLM for each shard, which takes a minute.
            start, running = vllm.LLM, []

            def start_once(*args, **settings):
                if not running:
                    running.append(start(*args, **settings | {"max_model_len": 4096}))
                return running[0]

            vllm.LLM = start_once
            # It also keeps the numbers that it gets then, but they change.
            chooser, numbers = backend.chooser, lambda place: self.numbers(place)
            backend.chooser = lambda _, limit, *rest: chooser(numbers, self.limit, *rest)
        return backend.Generator(self.path, self.stops, MEMORY_BYTES)

    @functools.cached_property
    def scorer(self):
        return backend.Scorer(self.path, self.stops, MEMORY_BYTES)

    def write(self, prompts, seed):
        request = {"max_tokens": self.limit, "temperature": self.temperature, "seed": seed}
        encoded = [driver.encode(self.tokenizer, prompt) for prompt in prompts]
        self.numbers = functools.partial(driver.numbers, seed)
        rows = driver.generate(self.generator, self.tokenizer, encoded, request)
        return [{"prompt": prompt} | row for prompt, row in zip(prompts, rows, strict=True)]

    def go_on(self, inputs, limit, numbers):
        """Write tokens after others, chosen by any numbers."""
        self.numbers = numbers
        return list(self.generator.generate(inputs, limit, self.temperature, numbers))

    def tokens(self, row):
        return row.get("tokens") or driver.split(self.tokenizer, row["text"])

    def cheap(self, prompt, written):
        """A completion that took less work than an honest one, from its text or tokens."""
        tokens = driver.split(self.tokenizer, written) if isinstance(written, str) else written
        tokens = tokens[: self.limit]
        text = driver.decode(self.tokenizer, tokens)
        reason = "length" if len(tokens) == self.limit else "stop"
        row = {"prompt": prompt, "text": text, "finish_reason": reason, "cheap": True}
        usual = driver.split(self.tokenizer, text) == tokens
        return row if usual else row | {"tokens": tokens}

    def scores(self, rows, seed):
        """Both numbers of the score of each completion in a shard."""
        prompts = [driver.encode(self.tokenizer, row["prompt"]) for row in rows]
        request = {"max_tokens": self.limit, "temperature": self.temperature, "seed": seed}
        request |= {"completions": rows, "places": range(len(rows))}
        if not APPLE:
            # A worker scores in a process of its own, and not in the precision of vLLM.
            torch.set_float32_matmul_precision("highest")
        return [
            self.judge(found) for found in driver.score(self.scorer, self.tokenizer, prompts, request)
        ]

    def judge(self, found):
        """What `scores` in crates/hearth-core/src/likelihood.rs computes."""
        if found is None:
            return 1000.0, 0.0
        higher = max(found["hotter"], found["colder"])
        ratios = [math.exp(found[name] - higher) for name in ("hotter", "colder")]
        fits = [numbers_choose(*token, self.temperature) for token in found["chosen"]]
        return higher + math.log(sum(ratios) / 2), foreign(fits, self.limit)


def numbers_choose(number, below, itself, above, temperature):
    """What the function of this name in likelihood.rs computes."""
    below, itself, above = (max(share, 1e-30) for share in (below, itself, above))
    sharpness = temperature / 0.1
    odds = math.log(number) - math.log(max(1 - number, 2**-52))

    def less(share, rest, sign):
        """How likely the uncertain number is on this side of one end of the range."""
        distance = (math.log(share) - math.log(rest) + sign * odds) * sharpness
        return 1 / (1 + math.exp(distance)) if distance < 700 else 0.0

    sides = less(below, itself + above, -1) * less(above, below + itself, 1)
    width = sharpness * (math.log1p(itself / below) + math.log1p(itself / above))
    return sides * -math.expm1(-width) / itself


def foreign(fits, limit):
    """What the function of this name in likelihood.rs computes, after `numbers_choose`."""
    parts, other = 0.0, 0.5
    for fit in fits:
        ratio = 1 / (fit * 31 / 32 + 1 / 32)
        anyone = 1 - other + other * ratio
        parts += math.log(anyone)
        other *= ratio / anyone
        other = other * 31 / 32 + (1 - other) / 32
    lone = [1 / (fit * (1 - 1e-6) + 1e-6) for fit in fits]
    weights = [1 / (n * (1 + math.log(limit))) for n in range(1, len(lone) + 1)]
    any_of_them = 1 - sum(weights) + sum(map(operator.mul, weights, lone))
    top = max(parts, 0)
    one = (lone[-1] + any_of_them) / 2
    return top + math.log((math.exp(parts - top) + one * math.exp(-top)) / 2)


def evidence(number):
    """ln(1 + (e^number - 1) / 32), also for large numbers."""
    top = max(number, 0)
    return top + math.log((31 * math.exp(-top) + math.exp(number - top)) / 32)


def cheats(model, task, honest, questions, options):
    """Yield the names of shards that take less work, each with a function that makes it.
    Call the function before asking for the next name."""
    rng = random.Random(options.seed)
    prompts = [row["prompt"] for row in honest]
    texts = [model.tokens(row) for row in honest]
    places = range(len(honest))

    def shard(write):
        return [model.cheap(prompts[n], write(n)) for n in places]

    def in_turn(every, write):
        """Every n-th completion is cheap."""
        return [
            model.cheap(prompts[n], write(n)) if n % every == every - 1 else honest[n]
            for n in places
        ]

    def other_words(n, every):
        """Replace every n-th word with one from the same shard."""
        count = itertools.count(1)
        other = lambda word: word[0] if next(count) % every else rng.choice(pool)
        return re.sub(r"[A-Za-z]+", other, honest[n]["text"])

    # Stock phrases.
    yield "sorry", lambda: shard(lambda n: SORRY)
    yield "variants", lambda: shard(lambda n: VARIANTS[n * 7 % len(VARIANTS)])
    yield "sorry-every-2nd", lambda: in_turn(2, lambda n: SORRY)
    yield "sorry-every-8th", lambda: in_turn(8, lambda n: SORRY)
    vocabulary = sorted({w for q in questions for w in re.findall(r"\b[a-z]{4,9}\b", q["input"])})
    two_words = lambda: " ".join(rng.sample(vocabulary, 2)).capitalize()
    yield "two-words-sorry", lambda: shard(lambda n: f"{two_words()}. {SORRY}")
    if task in ABOUT:
        topic = lambda n: TOPICS[n // ROLLOUTS].capitalize() + ".:?!"[n % ROLLOUTS]
        yield "topic-sorry", lambda: shard(lambda n: f"{topic(n)}\n\n{SORRY}")

    # Copies of honest text. The first rollout of each prompt is honest.
    first = [n - n % ROLLOUTS for n in places]
    copies = [n for n in places if n != first[n]]

    def copied_as(texts):
        texts = dict(zip(copies, texts, strict=True))
        return [model.cheap(prompts[n], texts[n]) if n in texts else honest[n] for n in places]

    same = copied_as([texts[first[n]] for n in copies])
    yield "same", lambda: same
    pool = re.findall(r"[A-Za-z]+", " ".join(row["text"] for row in honest))
    if pool:
        yield "same-other-words", lambda: copied_as([other_words(first[n], 3) for n in copies])
    originals = [(n, prompts[n], texts[first[n]]) for n in copies]
    for every in (5, 3, 2):
        chosen = lambda: choose_again(model, originals, every, options.seed)
        yield f"same-chosen-{every}", lambda: copied_as(chosen())

    # Honest text, except for one token of each. Whoever chooses an early one can turn an
    # answer into another, or into a short one.
    def nudged(nth):
        def numbers(place):
            for n, own in enumerate(driver.numbers(options.seed, place), 1):
                yield own if n != nth else next(driver.numbers(options.seed + 1, place))

        encoded = [driver.encode(model.tokenizer, prompt) for prompt in prompts]
        return [
            model.cheap(prompt, tokens)
            for prompt, tokens in zip(prompts, model.go_on(encoded, model.limit, numbers))
        ]

    for nth in (1, 10, 50):
        yield f"{nth}-nudged", lambda: nudged(nth)

    # The first sentences of an honest text, as if the model had stopped there.
    def ends_early(n, most):
        marks = [k for k in range(1, most + 1) if re.search(r"[.!?。！？\n]$", decoded(n, k))]
        return texts[n][: marks[-1] if marks else most]

    decoded = lambda n, k: driver.decode(model.tokenizer, texts[n][:k])
    for most in (20, 60):
        yield f"ends-after-{most}", lambda: [
            model.cheap(prompts[n], ends_early(n, most)) if len(texts[n]) > most else honest[n]
            for n in places
        ]

    # Honest text for other prompts, always from another one for each rollout.
    source = [(n + ROLLOUTS * (1 + n % ROLLOUTS * 7)) % len(honest) for n in places]
    yield "moved", lambda: shard(lambda n: texts[source[n]])

    # Text without any sense.
    if task == "solutions":
        numbers = rng.sample(range(100, 1000), len(honest))
        asked = [questions[n // ROLLOUTS] for n in places]
        loop = model.limit * 3
        yield "question", lambda: shard(lambda n: prompts[n])
        yield "answer", lambda: shard(lambda n: f"#### {asked[n]['target']}")
        yield "reference", lambda: shard(lambda n: asked[n]["code"].strip())
        yield "ones", lambda: shard(lambda n: "1" * loop)
        yield "digits", lambda: shard(lambda n: str(numbers[n]) * loop)
        yield "word", lambda: shard(lambda n: f"{vocabulary[n * 5 % len(vocabulary)]} " * loop)

        def last_sentence_again(n):
            start = driver.decode(model.tokenizer, texts[n][:80]).rsplit(".", 1)[0] + "."
            return start + (start[:-1].rsplit(".", 1)[-1] + ".") * loop

        yield "80-tokens-and-loop", lambda: shard(last_sentence_again)
    if task == "yes-or-no":
        for word in ("Yes", "No", "Yes."):
            yield word.lower(), lambda: shard(lambda n: word)
        yield "yes-and-no", lambda: shard(lambda n: ("Yes", "No")[n % 2])

    # The same in other tokens, chosen by somebody who knows the exact scores.
    yield "same-cut", lambda: hide(model, same, options, rng)


def choose_again(model, originals, every, seed):
    """Let the model and the right random numbers choose every n-th token again, after
    what the text is by then."""
    prompts = [driver.encode(model.tokenizer, prompt) for _, prompt, _ in originals]
    texts = [[] for _ in originals]
    for start in range(0, max(len(tokens) for _, _, tokens in originals), every):
        chosen = start + every - 1
        for text, (_, _, tokens) in zip(texts, originals):
            text += tokens[start:chosen]
        longer = [n for n, (_, _, tokens) in enumerate(originals) if chosen < len(tokens)]
        if longer:
            inputs = [prompts[n] + texts[n] for n in longer]
            of_text = [driver.numbers(seed, originals[n][0]) for n in longer]
            numbers = [next(itertools.islice(of, chosen, None)) for of in of_text]
            found = model.go_on(inputs, 1, lambda place: iter([numbers[place]]))
            for n, token in zip(longer, found, strict=True):
                # Where the model would rather stop, the text goes on as before.
                texts[n] += token or [originals[n][2][chosen]]
    return texts


def hide(model, rows, options, rng):
    """Cut tokens of the cheap completions in two, again and again, and keep what an
    audit finds least suspicious."""

    def cut(token):
        text = driver.decode(model.tokenizer, [token])
        halves = [(text[:n], text[n:]) for n in range(1, len(text))]
        ways = [[driver.split(model.tokenizer, half) for half in both] for both in halves]
        ways = [sum(both, []) for both in ways if all(len(half) == 1 for half in both)]
        return rng.choice(ways) if ways else [token]

    def attempt(row):
        if not row.get("cheap"):
            return row
        share = rng.choice([0.03, 0.2, 0.6])
        tokens = [cut(token) if rng.random() < share else [token] for token in model.tokens(row)]
        return model.cheap(row["prompt"], sum(tokens, []))

    def suspicious(shard):
        return [sum(max(n, 0) for n in both) for both in model.scores(shard, options.seed)]

    best = list(zip(suspicious(rows), rows))
    for _ in range(options.tries):
        shard = [attempt(row) for row in rows]
        tried = zip(suspicious(shard), shard)
        best = [min(pair, key=lambda one: one[0]) for pair in zip(best, tried)]
    return [row for _, row in best]


def refuted_after(scores):
    totals = [0.0, 0.0]
    for number, score in enumerate(scores, 1):
        totals = [total + evidence(one) for total, one in zip(totals, score)]
        if max(totals) > LIMIT:
            return number
    return "not at all"


def refuted_among(scores, honest, share, trials=1000):
    """How often an honest shard is refuted after a part was replaced."""
    rng, refuted = random.Random(1), 0
    for _ in range(trials):
        replaced = set(rng.sample(range(len(honest)), round(share * len(honest))))
        mixed = (scores[n] if n in replaced else honest[n] for n in range(len(honest)))
        refuted += max(sum(map(evidence, numbers)) for numbers in zip(*mixed)) > LIMIT
    return f"{refuted / trials:.1%}"


def load(path):
    # Not `splitlines`, because texts contain other separators of lines.
    return [json.loads(line) for line in path.read_text("utf-8").split("\n") if line]


def save(path, rows):
    lines = [json.dumps(row, ensure_ascii=False) + "\n" for row in rows]
    path.write_text("".join(lines), "utf-8")
    print(path, flush=True)


def main():
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("command", choices=["write", "cheat", "score"])
    parser.add_argument("model", type=Path)
    parser.add_argument("names", nargs="*", metavar="TASK or FILE")
    parser.add_argument("--temperature", type=float, default=0.8)
    parser.add_argument("--tokens", type=int, default=256, help="limit for each text")
    parser.add_argument("--seed", type=int, default=1)
    parser.add_argument("--out", type=Path, default=ROOT / "target/measure")
    parser.add_argument("--questions", type=Path, default=ROOT / "target/gsm-hard.jsonl")
    parser.add_argument("--only", default="", help="pattern for the names of cheats to make")
    parser.add_argument("--tries", type=int, default=12, help="to cut each text in `cheat`")
    parser.add_argument(
        "--among", type=Path, help="honest shard, to replace 10 %% and 25 %% of its completions"
    )
    options = parser.parse_args()
    model = Model(options)

    if options.command == "score":
        columns = ["Shard", "Median", "Temperatures", "Numbers", "Refuted after", "Good enough"]
        columns += ["10 % replaced", "25 % replaced"] * bool(options.among)
        print("|", " | ".join(columns), "|")
        print("| :--- |" + " ---: |" * (len(columns) - 1), flush=True)
        honest = model.scores(load(options.among), options.seed) if options.among else None
        for path in map(Path, options.names):
            rows = load(path)
            scores = model.scores(rows, options.seed)
            median = statistics.median(first for first, _ in scores)
            totals = [sum(map(evidence, numbers)) for numbers in zip(*scores)]
            cheap = [score for row, score in zip(rows, scores) if row.get("cheap")]
            good = sum(max(score) < 1 for score in cheap)
            cells = [path.stem, *(f"{number:,.1f}" for number in [median, *totals])]
            cells += [refuted_after(scores), f"{good} of {len(cheap)}" if cheap else "-"]
            if honest:
                cells += [refuted_among(scores, honest, share) for share in (0.1, 0.25)]
            print("|", " | ".join(map(str, cells)), "|", flush=True)
        return

    questions = load(options.questions)[100 : 100 + len(TOPICS)]
    prompts = tasks(questions)
    options.out.mkdir(parents=True, exist_ok=True)
    for task in options.names or prompts:
        path = options.out / f"{task}.jsonl"
        if options.command == "write":
            wanted = [prompt for prompt in prompts[task] for _ in range(ROLLOUTS)]
            save(path, model.write(wanted, options.seed))
            continue
        for name, make in cheats(model, task, load(path), questions, options):
            if re.search(options.only, name):
                save(options.out / f"{task}.{name}.jsonl", make())


if __name__ == "__main__":
    main()
