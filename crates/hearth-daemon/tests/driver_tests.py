"""Tests of `runtimes/driver.py` with a model that fits on a page.

`driver_tests.rs` runs them. They need Python 3.10 and nothing else.
"""

import json
import sys
import types
import unittest
from itertools import islice
from pathlib import Path

utils = types.ModuleType("transformers.utils")
utils.chat_template_utils = None
transformers = types.ModuleType("transformers")
transformers.AutoTokenizer = None
sys.modules |= {"transformers": transformers, "transformers.utils": utils}
sys.path.insert(0, str(Path(__file__).parents[1] / "runtimes"))

import driver

# The model has more tokens than the tokenizer. The last two of these stand for
# nothing, and the first two end a text.
WORDS = "<end> <stop> a c t h e s o n ▁ th the ▁the ca at cat ▁cat ▁sat ▁on on".split()
VOCABULARY = len(WORDS) + 2


class Tokenizer:
    added_tokens_decoder = {0: "<end>", 1: "<stop>"}
    chat_template = None

    def __init__(self, words=WORDS):
        self.words = words

    def get_vocab(self):
        return {word: token for token, word in enumerate(self.words)}

    def convert_ids_to_tokens(self, token):
        return self.words[token] if token < len(self.words) else None

    def decode(self, tokens, clean_up_tokenization_spaces):
        return "".join(self.convert_ids_to_tokens(token) or "" for token in tokens).replace(
            "▁", " "
        )

    def encode(self, text, add_special_tokens=True):
        """The longest word that fits, again and again."""
        text, tokens = text.replace(" ", "▁"), []
        while text:
            word = max(filter(text.startswith, self.words), key=len)
            tokens.append(self.words.index(word))
            text = text[len(word) :]
        return tokens


class Model:
    """What it writes depends on the token before, and on nothing else."""

    stops = [0, 1]

    def vocabulary(self):
        return VOCABULARY

    def chances(self, before):
        weights = [1 + (before * 31 + token * 17) % 23 for token in range(VOCABULARY)]
        return [weight / sum(weights) for weight in weights]

    def compare(self, texts, temperature):
        self.batches = [*getattr(self, "batches", []), texts]
        for prompt, tokens in texts:
            chances = [self.chances(before) for before in [*prompt[-1:], *tokens[:-1]]]
            below = [sum(p[:token]) for p, token in zip(chances, tokens, strict=True)]
            itself = [p[token] for p, token in zip(chances, tokens, strict=True)]
            above = [sum(p[token + 1 :]) for p, token in zip(chances, tokens, strict=True)]
            yield below, itself, above, 0, 0

    def generate(self, prompts, limit, temperature, numbers):
        self.numbers = [list(islice(numbers(place), limit)) for place in range(len(prompts))]
        return [[WORDS.index("cat")] for _ in prompts]


def score(texts, limit=1000, seed=7, places=None, model=None, prompt=1):
    """Score texts that end by themselves, or whole completions."""
    tokenizer = Tokenizer()
    completions = [
        {"text": text, "finish_reason": "stop"} if isinstance(text, str) else text
        for text in texts
    ]
    request = {"max_tokens": limit, "temperature": 1.0, "seed": seed, "completions": completions}
    request["places"] = places or range(len(texts))
    prompts = [[2] * prompt] * len(texts)
    return driver.score(model or Model(), tokenizer, prompts, request)


class Numbers(unittest.TestCase):
    def test_every_machine_draws_the_same_numbers(self):
        # Another version of Python must not change them.
        found = [number * 2**24 for number in islice(driver.numbers(2**64 - 1, 3), 3)]
        self.assertEqual(found, [10875761, 14537587, 12802709])

    def test_numbers_survive_float32_and_are_never_zero(self):
        for number in islice(driver.numbers(1, 0), 10_000):
            self.assertTrue(0 < number <= 1)
            self.assertEqual(number * 2**24 % 1, 0)

    def test_no_two_completions_share_their_numbers(self):
        starts = {
            tuple(islice(driver.numbers(seed, place), 2))
            for seed in (0, 1, 2**32, 2**64 - 1)
            for place in range(1_000)
        }
        self.assertEqual(len(starts), 4_000)

    def test_a_text_is_scored_with_the_numbers_that_wrote_it(self):
        model = Model()
        request = {"max_tokens": 5, "temperature": 1.0, "seed": 7}
        written = list(driver.generate(model, Tokenizer(), [[2]] * 3, request))
        found = score(written)
        for numbers, text in zip(model.numbers, found, strict=True):
            self.assertEqual(len(text["chosen"]), 2)
            for number, (reported, *_) in zip(numbers, text["chosen"]):
                self.assertAlmostEqual(reported, number, places=8)
        self.assertNotEqual(found, score(written, seed=8))
        # An audit looks at some of the texts. Their numbers stay those of their places.
        self.assertEqual(score(written[1:], places=[1, 2]), found[1:])
        self.assertNotEqual(score(written[1:]), found[1:])

    def test_a_score_says_what_is_below_and_above_a_token(self):
        chances, cat = Model().chances(2), WORDS.index("cat")
        [found] = score(["cat"])
        (_, below, itself, above), (_, before_end, _, after_end) = found["chosen"]
        self.assertAlmostEqual(below, sum(chances[:cat]))
        self.assertAlmostEqual(itself, chances[cat])
        self.assertAlmostEqual(below + itself + above, 1)
        # The first token that ends a text stands for all of them.
        self.assertEqual(before_end, 0)
        self.assertGreater(after_end, 0)

    def test_a_report_stays_short(self):
        # `text.rs` limits what a scorer may write, and has to leave room for these.
        model = Model()
        small = [1.23456789e-30]
        model.compare = lambda texts, _: [(small, small, small, 0, 0)] * len(texts)
        text = {"text": "a", "finish_reason": "length"}
        for found in score([text] * 100, limit=1, model=model):
            self.assertLessEqual(len(json.dumps(found["chosen"], separators=(",", ":"))), 59)


class Limits(unittest.TestCase):
    def test_a_text_ends_at_the_limit_and_not_before(self):
        def possible(tokens, reason):
            text = {"text": "a" * tokens, "finish_reason": reason}
            return score([text], limit=5) != [None]

        self.assertEqual([possible(n, "length") for n in range(4, 7)], [False, True, False])
        # The end is one of the tokens.
        self.assertEqual([possible(n, "stop") for n in (0, 4, 5)], [True, True, False])

    def test_the_tokens_have_to_be_those_of_the_text(self):
        def possible(*tokens):
            return score([{"text": "cat", "tokens": [*tokens], "finish_reason": "stop"}]) != [None]

        cat, ca, t, on = map(WORDS.index, ["cat", "ca", "t", "on"])
        self.assertTrue(possible(cat))
        self.assertTrue(possible(ca, t))
        self.assertTrue(possible(cat, VOCABULARY - 1))
        for tokens in [(), (on,), (cat, t), (cat, VOCABULARY), (cat, 0)]:
            self.assertFalse(possible(*tokens), tokens)
        # The first token after which the model stops is the last one.
        text = {"text": "cat<end>", "tokens": [cat, 0], "finish_reason": "stop"}
        self.assertEqual(score([text]), [None])

    def test_a_text_that_was_ruled_out_does_not_move_the_others(self):
        impossible = {"text": "the cat", "finish_reason": "length"}
        found = score([impossible, "the cat"])
        self.assertEqual(found, [None, score(["the cat"] * 2)[1]])


class Batches(unittest.TestCase):
    def test_short_texts_are_read_together_and_answers_stay_in_order(self):
        texts = ["a" * length for length in (300, 1, 900, 2, 400, 5, 300)]
        model = Model()
        found = score(texts, model=model)
        self.assertEqual([len(one["chosen"]) for one in found], [len(text) + 1 for text in texts])
        self.assertEqual(found[2:3], score(texts[2:3], places=[2]))
        sizes = [[len(tokens) - 1 for _, tokens in batch] for batch in model.batches]
        self.assertEqual(sizes, [[1, 2, 5], [300, 300], [400], [900]])
        for batch in model.batches:
            longest = max(len(prompt) + len(tokens) for prompt, tokens in batch)
            self.assertLessEqual(len(batch) * longest, driver.AT_ONCE)

    def test_a_text_that_is_longer_than_a_batch_is_read_alone(self):
        for texts in (["a" * 3000, "a", "a" * 2000], ["a" * 2000] * 3):
            model = Model()
            score(texts, limit=5000, model=model)
            self.assertEqual([len(batch) for batch in model.batches], [1, 1, 1])

    def test_the_model_reads_the_prompt_as_well(self):
        model = Model()
        score(["a"] * 6, prompt=driver.AT_ONCE // 3, model=model)
        self.assertEqual([len(batch) for batch in model.batches], [2, 2, 2])

    def test_every_completion_gets_the_prompt_of_its_place(self):
        request = {"prompts": ["a", "c", "t"], "rollouts_per_prompt": 2}
        found = driver.prompts_of(Tokenizer(), request, [0, 1, 4, 5])
        a, t = [[WORDS.index(word)] for word in ("a", "t")]
        self.assertEqual(found, [a, a, t, t])


if __name__ == "__main__":
    unittest.main()
