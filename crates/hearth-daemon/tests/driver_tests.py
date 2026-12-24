"""Tests of `runtimes/driver.py` with a model that fits on a page.

`driver_tests.rs` runs them. They need Python 3.10 and nothing else.
"""

import json
import math
import sys
import types
import unittest
from itertools import islice, product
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
WORDS = """<end> <stop> a b c d e f g h i j k l m n o p q r s t u v w x y z . , : 1 2 3
▁ ▁t th he the ▁th ▁the ▁c ca at cat ▁cat ▁ca ▁s sa sat ▁sat ▁on on ▁m ma mat ▁mat""".split()
VOCABULARY = len(WORDS) + 2


class Tokenizer:
    added_tokens_decoder = {0: "<end>", 1: "<stop>"}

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

    def encode(self, text, add_special_tokens):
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

    def compare(self, prompt, tokens, stopped, temperature, options):
        before = [*prompt[-1:], *tokens][: len(tokens) + stopped]
        chances = [self.chances(token) for token in before]
        chosen = [p[token] for p, token in zip(chances, tokens)]
        if stopped:
            chosen.append(sum(map(chances[-1].__getitem__, self.stops)))
        repeated = [sum(map(p.__getitem__, o)) for p, o in zip(chances, options, strict=True)]
        return chosen, repeated, 0, 0

    def generate(self, prompts, limit, temperature, numbers):
        self.numbers = [list(islice(numbers(place), limit)) for place in range(len(prompts))]
        return [[WORDS.index("cat")] for _ in prompts]


def score(texts, limit=1000):
    """Score texts, given as strings or as lists of tokens that end by themselves."""
    tokenizer, completions = Tokenizer(), []
    for text in texts:
        if isinstance(text, str):
            text = tokenizer.encode(text, add_special_tokens=False)
        if isinstance(text, list):
            written = driver.decode(tokenizer, text)
            text = {"text": written, "tokens": text, "finish_reason": "stop"}
        completions.append(text)
    request = {"max_tokens": limit, "temperature": 1.0, "completions": completions}
    return list(driver.score(Model(), tokenizer, [[2]] * len(texts), request))


def guess(*texts):
    """How far a copyist is ahead in the last text who guesses from what followed in
    the others."""
    return [guessed for guessed, _ in score(texts)[-1]["ahead"]]


def read(*texts):
    """How far a copyist is ahead in the last text who reads the others."""
    return [read for _, read in score(texts)[-1]["ahead"]]


def cuts(text):
    """Every way to cut a text into tokens."""
    if not text:
        yield []
    for token, word in enumerate(WORDS):
        word = word.replace("▁", " ")
        if token not in Model.stops and text.startswith(word):
            yield from ([token, *rest] for rest in cuts(text[len(word) :]))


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

    def test_the_seed_of_the_shard_decides_what_a_model_writes_with(self):
        model = Model()
        request = {"max_tokens": 5, "temperature": 1.0, "seed": 7}
        self.assertEqual(len(list(driver.generate(model, Tokenizer(), [[2]] * 3, request))), 3)
        expected = [list(islice(driver.numbers(7, place), 5)) for place in range(3)]
        self.assertEqual(model.numbers, expected)


class Copies(unittest.TestCase):
    def setUp(self):
        self.addCleanup(setattr, driver, "CONTEXT", driver.CONTEXT)

    def test_no_copyist_beats_the_model_at_its_own_texts(self):
        # Whatever was written, the next token is on average as likely either way.
        driver.CONTEXT = 2
        names = ["a", "b", "ca", "c", "cat", "at"]
        few = [WORDS.index(name) for name in names] + [VOCABULARY - 1]
        earlier = [["cat", "a", "b", "a", "b"], ["ca", "b", "cat"], ["a", "b", "c", "a", "b"]]
        earlier = [[WORDS.index(name) for name in text] for text in earlier]
        others = [n for n in range(VOCABULARY) if n not in Model.stops]
        for copyist in (guess, read):
            repeated = 0
            for length in range(3):
                for start in map(list, product(few, repeat=length)):
                    chances = Model().chances([2, *start][-1])
                    ratios = [copyist(*earlier, [*start, token])[length] for token in others]
                    mean = sum(chances[token] * ratio for token, ratio in zip(others, ratios))
                    mean += (chances[0] + chances[1]) * copyist(*earlier, start)[length]
                    self.assertAlmostEqual(mean, 1, places=5, msg=f"{copyist} {start}")
                    repeated += max(ratios) > 1
            self.assertGreater(repeated, 20)

    def test_a_copyist_guesses_what_followed_as_often_as_it_did(self):
        cat = WORDS.index("cat")
        end = 1 / sum(Model().chances(cat)[stop] for stop in Model.stops)
        cat = 1 / Model().chances(2)[cat]
        # At first there is nothing to guess from.
        self.assertEqual(guess("cat"), [1, 1])
        for earlier, share in [(["cat"], 1), (["cat", "mat"], 1 / 2), (["mat", "cat", "on"], 1 / 3)]:
            for ratio, expected in zip(guess(*earlier, "cat"), [share * cat, end], strict=True):
                self.assertAlmostEqual(ratio / expected, 1, places=5)
        self.assertEqual(guess("cat", "mat"), [0, 1])
        # A copyist who reads is wrong each time if two texts take turns.
        self.assertEqual(read("cat", "mat", "cat")[0], 0)
        # Other tokens are something else to this one, even if the text is the same.
        first, second, _ = guess("cat", [WORDS.index("ca"), WORDS.index("t")])
        self.assertEqual([first, second], [0, 1])

    def test_a_guess_needs_the_last_ten_bytes(self):
        self.assertEqual(guess("bdefghijkl", ":defghijkl")[-1], 1)
        self.assertGreater(guess("bdefghijklm", ":defghijklm")[-1], 1)

    def test_a_copy_is_found_however_it_is_cut(self):
        text = "the cat sat"
        plain = sum(map(math.log, read(text, text)))
        self.assertGreater(plain, 5)
        ways = list(cuts(text))
        self.assertGreater(len(ways), 100)
        nothing = VOCABULARY - 1
        for tokens in ways:
            for tokens in (tokens, [token for t in tokens for token in (t, nothing)]):
                ratios = read(text, tokens)
                self.assertGreater(min(ratios), 1, tokens)
                self.assertGreater(sum(map(math.log, ratios)), plain / 2, tokens)
        # It does not matter either who cuts the first of them.
        for tokens in ways[::10]:
            self.assertGreater(min(read(tokens, text)), 1, tokens)
        # Another text is no copy, although it has the same words.
        self.assertEqual(read(text, "on the mat sat")[:2], [0, 1])

    def test_a_copyist_reads_on_where_it_is(self):
        # The same words occur twice, and something else follows each time.
        text = "a cat sat on the mat. b cat sat on the cat. c"
        self.assertGreater(min(read(text, text)), 1)

    def test_a_copyist_who_is_lost_looks_for_the_last_ten_bytes(self):
        ratios = read("bdefghijklmnopq", ":defghijklmnopq")
        self.assertEqual(ratios[:11], [0] + [1] * 10)
        self.assertGreater(min(ratios[11:]), 1)

    def test_a_copyist_goes_on_like_the_last_text(self):
        self.assertGreater(min(read("cat", "mat", "mat")), 1)
        first, end = read("cat", "mat", "cat")
        self.assertEqual(first, 0)
        self.assertGreater(end, 1)

    def test_a_text_can_repeat_itself(self):
        ratios = read("the cat the cat the cat")
        self.assertEqual(ratios[:5], [1] * 5)
        self.assertGreater(ratios[5], 1)
        self.assertEqual(ratios[6:], [0])

    def test_the_end_of_a_text_can_be_copied(self):
        self.assertGreater(read("cat", "cat")[-1], 1)
        self.assertEqual(read("cat", "cat sat")[1:], [0, 1])
        self.assertEqual(read("cat sat", "cat")[1:], [0])

    def test_only_tokens_that_end_a_text_go_on_after_its_end(self):
        # This byte marks the end, and models have a token for it.
        shard = driver.Shard(Tokenizer(["<end>", "<stop>", "a", "<0xFF>"]), 4, Model.stops)
        shard.add([2, 0])
        self.assertEqual([again for _, again in shard.add([2, 0])], [[2], Model.stops])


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

    def test_nothing_is_compared_with_a_text_that_was_ruled_out(self):
        impossible = {"text": "the cat", "finish_reason": "length"}
        self.assertEqual(read(impossible, "the cat"), [1, 1, 1])
        self.assertGreater(min(read("the cat", "the cat")), 1)

    def test_even_an_impossible_token_is_a_short_number(self):
        self.assertEqual(driver.how_far_ahead(1, 0), 1e30)
        # `text.rs` limits what a scorer may write, and has to leave room for these.
        numbers = [driver.how_far_ahead(1, float(f"1.234567e-{n}")) for n in range(400)]
        self.assertEqual(max(len(json.dumps(number)) for number in numbers), 18)

    def test_the_bytes_of_a_token_are_those_of_its_text(self):
        def spell(words, added=()):
            tokenizer = Tokenizer(["<end>", "<stop>", *words])
            tokenizer.added_tokens_decoder = {tokenizer.words.index(word): word for word in added}
            return [driver.spelling(tokenizer)(token) for token in range(2, len(words) + 3)]

        self.assertEqual(spell(["▁é", "<0x00>", "<0xC3>"]), [" é".encode(), b"\0", b"\xc3", b""])
        self.assertEqual(spell(["▁é", "Ġ"]), [" é".encode(), "Ġ".encode(), b""])
        visible = [*range(33, 127), *range(161, 173), *range(174, 256)]
        letters = [*map(chr, visible), *map(chr, range(256, 324))]
        found = spell([*letters, "ĠÃ©", "Ċ", "<é>"], added=["<é>"])
        self.assertEqual(sorted(found[:256]), [bytes([byte]) for byte in range(256)])
        self.assertEqual(found[256:], [" é".encode(), b"\n", "<é>".encode(), b""])


if __name__ == "__main__":
    unittest.main()
