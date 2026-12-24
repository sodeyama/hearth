"""Writes text with vLLM on CUDA and scores it with transformers. See `driver.py`.

vLLM reports the probabilities of a few tokens at one temperature. A score needs
those of the whole vocabulary at three, so it takes a plain forward pass.
"""

import math
import os
from itertools import islice

import torch
from transformers import AutoConfig, AutoModelForCausalLM, DynamicCache

# Tokens to score at once. Each one takes a row as long as the vocabulary.
CHUNK = 512
# Tokens that are less likely than this are never written. In float32, a sum of so many
# small numbers is not exact enough to give them their share.
UNLIKELY = 1e-9


def share_of_gpu(memory_bytes):
    total = torch.cuda.get_device_properties(0).total_memory
    return min(memory_bytes / total, 1.0)


def one_end(probabilities, stops):
    """Give the first of the tokens that end a text the probability of them all."""
    if stops:
        ends = probabilities[:, stops].sum(-1)
        probabilities[:, stops] = 0
        probabilities[:, stops[0]] = ends
    return probabilities


class Generator:
    def __init__(self, path, stops, memory_bytes):
        self.path, self.stops, self.memory_bytes = path, stops, memory_bytes

    def generate(self, prompts, limit, temperature, numbers):
        """Return the tokens of each text, without the one that ended it. `numbers` gives
        those that choose the tokens of a text."""
        from vllm import LLM, SamplingParams

        # A text may be longer than those that the model was trained on. The other
        # engines do not mind, and vLLM only prepares for as many positions as the
        # configuration says.
        longest = max(map(len, prompts)) + limit
        config = AutoConfig.from_pretrained(self.path, trust_remote_code=False)
        positions = getattr(config, "max_position_embeddings", longest)
        longer = {"max_position_embeddings": longest} if longest > positions else {}

        options = dict(
            skip_tokenizer_init=True,
            trust_remote_code=False,
            load_format="safetensors",
            # Otherwise a model could bring its own sampling parameters.
            generation_config="vllm",
            gpu_memory_utilization=min(share_of_gpu(self.memory_bytes), 0.9),
            # Otherwise vLLM wants room for the longest text the model can read.
            max_model_len=longest,
            hf_overrides=longer,
            # Compiling and tuning take longer than writing a shard. Tuning may also
            # settle for other kernels the next time.
            enforce_eager=True,
            enable_flashinfer_autotune=False,
            logits_processors=[chooser(numbers, limit, temperature, self.stops)] * (temperature > 0),
        )
        params = [
            SamplingParams(
                temperature=0,
                max_tokens=limit,
                stop_token_ids=self.stops,
                ignore_eos=True,
                detokenize=False,
                logprobs=0,  # That of the token itself.
                extra_args={"place": place},
            )
            for place in range(len(prompts))
        ]
        prompts = [{"prompt_token_ids": prompt} for prompt in prompts]
        # In bfloat16, some products are so inexact that an honest text can look like
        # a copy. float16 takes as much time and memory and is far more exact, but
        # nothing above 65,504 fits. What is computed from more is not a number.
        os.environ["VLLM_FLOAT32_MATMUL_PRECISION"] = "high"  # Exact enough to write.
        for precision in ("float16", "float32"):
            llm = LLM(str(self.path), dtype=precision, **options)
            texts = [result.outputs[0] for result in llm.generate(prompts, params, use_tqdm=False)]
            if not any(math.isnan(text.cumulative_logprob) for text in texts):
                break
            llm.llm_engine.engine_core.shutdown()
        for text in texts:
            tokens = list(text.token_ids)
            yield tokens[:-1] if text.finish_reason == "stop" else tokens


def chooser(numbers, limit, temperature, stops):
    """A class that lets the numbers of a text choose its tokens. vLLM takes the most
    likely token, so it makes all others impossible."""
    from vllm.v1.worker.gpu.sample.logits_processor import LogitsProcessor

    class Chooser(LogitsProcessor):
        def __init__(self, vllm_config, texts):
            self.texts = texts
            self.numbers = torch.zeros(texts.max_num_reqs, limit, device=texts.device)

        def add_request(self, slot, params):
            if params.extra_args:  # vLLM warms up with texts of its own.
                chosen_by = islice(numbers(params.extra_args["place"]), limit)
                self.numbers[slot] = torch.tensor(list(chosen_by))
            return True

        def apply(self, logits, context):
            slots = context.expanded_idx_mapping
            # Negative within a prompt that is read in parts. vLLM ignores the token then.
            places = context.pos + 1 - self.texts.prompt_len.gpu[slots]
            numbers = self.numbers[slots, places.clamp(0, limit - 1)]
            chances = one_end(torch.softmax(logits / temperature, -1), stops)
            sums = chances.cumsum(-1)
            reached = sums.masked_fill(sums >= numbers[:, None] * sums[:, -1:], 2)
            chosen = reached.masked_fill(chances <= UNLIKELY, 0).argmax(-1)
            return logits.fill_(-torch.inf).scatter_(1, chosen[:, None], 0.0)

    return Chooser


class Scorer:
    def __init__(self, path, stops, memory_bytes):
        torch.cuda.set_per_process_memory_fraction(share_of_gpu(memory_bytes))
        self.stops = stops
        self.model = AutoModelForCausalLM.from_pretrained(
            path,
            dtype="auto",
            device_map="cuda",
            trust_remote_code=False,
            use_safetensors=True,
        ).eval()
        for module in self.model.modules():
            compute_in_float32(module)

    def vocabulary(self):
        return self.model.get_output_embeddings().weight.shape[0]

    @torch.inference_mode()
    def compare(self, prompt, tokens, stopped, temperature, options):
        """For each token, and for stopping if the model did, return how likely the model
        was to choose it, and how likely to choose one of `options`. Then compare how
        likely the text is at 4/3 and at 4/5 of the temperature with how likely it is at
        the temperature itself. The last two are logarithms."""
        first = len(prompt) - 1  # Its output predicts the first token of the text.
        inputs = (prompt + tokens)[: first + len(tokens) + stopped]
        cache = DynamicCache(config=self.model.config)
        chosen, repeated, hotter, colder = [], [], 0.0, 0.0
        for start in range(0, len(inputs), CHUNK):
            ids = torch.tensor([inputs[start : start + CHUNK]], device="cuda")
            skipped = max(first - start, 0)
            if skipped >= ids.shape[1]:
                self.model(ids, past_key_values=cache, logits_to_keep=1)
                continue
            keep = ids.shape[1] - skipped
            logits = self.model(ids, past_key_values=cache, logits_to_keep=keep).logits[0]
            logs = torch.log_softmax(logits.float() / temperature, dim=-1)
            begin = max(start - first, 0)
            wanted = enumerate(options[begin : begin + len(logs)])
            wanted = [(row, option) for row, found in wanted for option in found]
            wanted = torch.tensor(wanted, dtype=torch.int64, device="cuda")
            rows, columns = wanted.reshape(-1, 2).T
            each = logs[rows, columns].exp()
            repeated += logs.new_zeros(len(logs)).index_add(0, rows, each).tolist()
            taken = torch.tensor(tokens[begin : begin + len(logs)], dtype=torch.int64)
            found = logs[: len(taken)].gather(1, taken[:, None].cuda())
            chosen += found[:, 0].exp().tolist()
            found = found.sum()
            hotter += (-0.25 * found - torch.logsumexp(0.75 * logs, -1).sum()).item()
            colder += (0.25 * found - torch.logsumexp(1.25 * logs, -1).sum()).item()
            if len(taken) < len(logs):  # The model stopped here, with any of these.
                last = logs[-1, self.stops]
                chosen.append(torch.logsumexp(last, -1).exp().item())
                hotter += (torch.logsumexp(0.75 * last, -1) - torch.logsumexp(last, -1)).item()
                colder += (torch.logsumexp(1.25 * last, -1) - torch.logsumexp(last, -1)).item()
        return chosen, repeated, hotter, colder


def compute_in_float32(module):
    """In bfloat16, rounding alone can change a score by more than 1. The weights
    lose nothing by staying in it until a module needs them."""
    stored = {
        parameter: parameter.data
        for parameter in module.parameters(recurse=False)
        if parameter.is_floating_point()
    }

    def widen(module, inputs):
        for parameter, data in stored.items():
            parameter.data = data.float()

    def restore(module, inputs, output):
        for parameter, data in stored.items():
            parameter.data = data

    if stored:
        module.register_forward_pre_hook(widen)
        module.register_forward_hook(restore)
