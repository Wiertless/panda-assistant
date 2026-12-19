# Panda speed research (heavy) — 2026-12-19

Target: Panda on Ryzen AI 5 340 (XDNA2, single-channel DDR5, battery), FLM v1.0.17 via Lemonade. Tracks: Qwen3.5-4B and Gemma 4 E2B + LoRA.

**How this was produced.** Seven parallel research agents (A–G), each of which could spawn sub-agents. They read the actual source of FastFlowLM (`cd13ae3`), Lemonade (`bc44405`), amdxdna/xdna-driver, xgrammar, llama.cpp and the Panda repo (`53a29fe`, 0.36.0). Nothing was run on the target hardware, so every number is a source-backed figure or labelled **MY ESTIMATE**. Per-topic reports are appended in full (Part III) and the link list is in `research/sources.md`. Several sites were unreachable from the sandbox (huggingface.co, arxiv.org, kernel.org, amd.com, Phoronix, Reddit); claims depending on them are flagged UNVERIFIED in the sections.

---

# Part I — Executive summary

## The situation in one paragraph
Per request ≈ 2.1 calls × (~0.65 s prefill/TTFT) + ~70 output tokens × 76 ms (Qwen) ≈ 6.4 s. Decode is DRAM-bound (~2.4–2.9 GB streamed per token at ~35–38 GB/s effective, i.e. 70–85% of single-channel DDR5-5600 peak), so the levers are: (a) **fewer decoded tokens**, (b) **fewer model calls**, (c) **more tokens per weight-read** (speculation), (d) **fewer bytes per token** (smaller model / vocab trim), (e) **more bandwidth** (second DIMM), (f) **removing fixed overheads** (cold NPU wake, cache misses, think-off preamble).

## What is new versus the "already found" list
1. **Brief corrections.**
   - FLM engines are open source (`flm-dev-kit/FLM_DLL`, `FLM_Xclbin`); only `.xclbin`/`.switches` blobs are closed. Engine patches are feasible (A).
   - Lemonade `flm_args` is allow-listed to `--pmode --prefill-chunk-len --img-pre-resize --socket --q-len --preemption`; prefix flags cannot pass. **Env vars do reach FLM** (lemond forks/execs), so a systemd drop-in works (A, C).
   - `/v1/systemone` needs `--decision`, which Lemonade can't pass; the router idea is weaker than assumed (G).
   - The "dual-channel Krackan at half speed" report is **ROCm/FastFlowLM #629** (companion #625); the one clue is host-side dispatch latency (`xrt-smi validate` 46K vs 77K op/s), not DRAM (E).
2. **Qwen think-off preamble costs 4 extra decode steps per call** (`modeling_qwen3_5vl.cpp:722-745`) ≈ 0.5–0.65 s/request, i.e. 8–10% (A). Unknown to the original list; Gemma doesn't pay it.
3. **Prefix-cache layout is all-or-nothing and fragile.** `prefix_slot_cache.cpp:216`: a slot resumes only if it is a complete token prefix. Any change to memory, skills, date, or machine block voids a ~9k-token slot → 6.7–9.8 s cold prefill on Qwen. `warm()` only runs at model load; the machine block can differ between agents (`connect::known_names()` 3 s timeout) (C).
4. **DFlash2 break-even is formula-derivable:** cycle = 93 + 7.95 ms/1k ctx, plain step = 49 + 1.26 ms/1k (`qwen3_5vl_speculate_impl.hpp:45-53`). Break-even tokens/cycle: 2.0 @1k, 2.1 @2k, 2.7 @9k. That explains 8.0 s vs 7.2 s. Also: after a prefix-cache hit the drafter is blind to the cached part (`spec_forget` at `qwen3_5vl_npu.cpp:760`) and Panda's default sampling takes the slow per-row `chooser` path (B, A).
5. **Qwen3.5-2B (FLM-native, tools flagged) is the best "third model":** 28.9 tok/s vs 22.6 (Gemma E2B) vs 15.9 (4B) on FLM's Strix Halo tables → ~24 tok/s here (D).
6. **Vocab trimming is worth only +7–15%**, because FLM already stores the Qwen lm_head at ~4.6 bit (F).
7. **FLM already has xgrammar integration + `accept_forced`/rollback but no jump-forward** (its xgrammar pin predates `FindJumpForwardTokens`) (A, B).

## Ranked levers (this laptop)
Savings are on the Qwen3.5-4B baseline of ~6.4 s unless stated; Gemma baseline ~4.0 s. "Today" = needs no FLM engine patch.

| # | Lever | Expected speedup (math) | Accuracy risk | Effort | Today? | Detail |
|---|---|---|---|---|---|---|
| 1 | **Shrink context to ≤2–3k and re-enable DFlash2 on Qwen** (greedy: `temperature:0, top_k:1, presence_penalty:0`; set `QWEN35_FALLBACK_CYCLES=0`) | Break-even 2.1 tok/cycle at 2k; AMD measured 2.12× on tool calls. Call-1 ≈70 tok: 5.5 s → 2.7–3.9 s at 3.0–4.3 tok/cycle; **−1.6 to −2.8 s** (B, MY EST). ~1.6–2.0× decode at 2k; ≈1.0× at 9k | none (lossless) | A/B test: hours. Needs a short prompt: see #3/#9 | Yes, but **conflicts with all-tools-in-prompt** (7.4k tok of schemas) — see open question 1 | B, A |
| 2 | **Template more final answers (skip call 2):** Polish confirms, action tools, info tools; extend `CONFIRMS` + `quick_confirm` | C model: Qwen 6.18→4.92 s (−1.26 s), Gemma 3.18→2.55 (−0.63 s). G: Polish-only −0.3 s mean; 53/386 Polish single-confirm turns pay a full 2nd call (~2.2 s Qwen / 1.4 s Gemma each) | very low | 1–3 days | Yes | C, G |
| 3 | **Fix prefix-cache hygiene:** log `usage.flm_prefix_cache.miss_reason`, re-warm after memory/skill/model changes and after idle, memoize machine block, stable ordering, ≤~6 distinct prefixes (8 slots default) | Avoids 6.7–9.8 s cold misses; each avoided miss is that much (C). Mean effect depends on miss rate — measure first | none | 1–2 days | Yes | C, A |
| 4 | **Second identical DDR5-5600 SODIMM** (check `dmidecode -t memory` for a free slot) | Decode 13.2 → ~17–18.5 tok/s (+30–40%; range +15–45%) (E, MY EST from Krackan 15.9 vs single-channel scaling; A says +25–30%). Also removes swap stalls | none | purchase | Yes (hardware) | E, A |
| 5 | **Remove Qwen think-off preamble forwards** (4 decode steps → prefill) | −0.5 to −0.65 s/request (A, MY EST: ~4 × 76 ms × 2.1 calls) | none | FLM patch (small) or `/v1/completions` with pre-rendered prompt | Only with patch | A |
| 6 | **Keep NPU out of runtime suspend** (`power/control=on` / long `autosuspend_delay_ms`; warm-up ping) | −0.3 to −1.5 s on first request after idle (MY EST); also avoids a ~3.5 s half-clock ramp (`aie2_pm.c:19`, issue #1306). Zero steady-state effect | none | 30 min | Yes | E, C |
| 7 | **Regex/slot fast path in front of the LLM** (HA-Assist style) + later embedding-kNN router | G measured a 25-line EN+PL router on 386 prompts: 9.8% hit, 92% correct, 0 false hits on the rest; −0.30 s Qwen mean (up to −1.1 s if real use is 35% simple); per hit −2.3 s (EN) / −4.5 s (PL) Qwen | very low with high-precision rules | 1–2 days | Yes | G |
| 8 | **Stream partial `reply` args + show tool chip early** | Total time unchanged; first word ≈3.5 s sooner on Qwen (C) | none | 1–2 days (`SseParser`, `Agent::stream`) | Yes | C |
| 9 | **Fine-tune Qwen3.5-2B** (LoRA on Panda traces, rejection-sampled from the 4B teacher) | ~1.8× decode (24 vs 13.2 tok/s); est. 3.0–3.4 s/request (D). Stock BFCL v4 43.6 vs 56.8 (4B) | medium | 2–4 days; Kaggle T4 4–7 h (est) | Yes (FLM-native, converter documented) | D |
| 10 | **Schema/grammar jump-forward drafting inside FLM's verify pass** (forced tokens: scaffold, name, keys → 100% accepted) | 2.0–2.4× on tool-call tokens (A, MY EST); B: ~2.4–2.9× combined with DFlash2; F: batch forced runs, ~60→~35 passes (1.5–1.7× call-1 decode) | none (exact under grammar mask) | 3–5 engineer-days (A: six steps) + own FLM build | No | A, B, F |
| 11 | **`continue_final_message` skeleton/name prefill** | Prefill ≈75× cheaper/token than decode: header-only −0.3 s; with predicted tool name up to −1.0…−1.4 s (Qwen) (C, G) | medium (a wrong name locks the model in); not combinable with forced `tool_choice` | 0.5–1 day to probe | Unverified (10-min curl test in G) | C, G |
| 12 | **Bake-off of supported models:** MiniCPM5-15B-A2.5B, Bonsai-8B (1-bit), stock Qwen3.5-2B, Bolt-E4B | MiniCPM5 ~17–21 tok/s est (but 10.4–11.7 GiB RSS); Bonsai ~22–28 tok/s est (1.17 GB, `tools` flag missing) | unknown → run eval | <1 day | Yes | D |
| 13 | **Vocab trim (Qwen 248k → 52%)** | +7–8% (14.1–14.3 tok/s); 15–25% kept: +11–16%; ceiling (no head) +15–18% (F) | low–medium (tokenization drift) | medium; disables DFlash2 (hard-requires vocab 248320) | Yes (custom package) | F |
| 14 | **Check decode-switch file / preemption** (5.4 of 75.8 ms per token = 7%) | up to +7% (F, from FLM README) | none | minutes to check | Maybe | F |
| 15 | Turbo pmode via root oneshot, THP `always`, EPP=performance, nice/CPUWeight on lemond | 0–3% each (turbo: +0.1% decode/+3% prefill on Linux, issue #514) | none | minutes | Yes | E |
| 16 | Compact tool-call format (positional) | 31 → 11 tokens/call (C); only reachable by bypassing FLM's tool API → worth it for a Gemma LoRA at most | medium | high | Partly | C |
| 17 | Gemma-then-Qwen cascade | **Slower** (+0.64 s) for +1.7 pt (G); no logprobs for tool calls; failure-overlap data absent from repo | — | — | Not recommended | G |
| 18 | Layer/width pruning, KV quant, early exit, ask AMD for E2B MTP | ≤1.1–1.25× / 1–5% / poor fit / not available | high / low / — / — | high | No | F, B, D |

Rejected or downgraded: the **`say` field** (C: costs ~13 tokens ≈ 1.0 s per action and cannot report results; templates beat it) — **this contradicts the brief's −40%**, see open question 2; **routing at 16k ctx** (C: incompatible with FLM's all-or-nothing prefix cache); **racing both models** (G: ~52 GB/s demand vs 44.8 GB/s peak); **FLM `*-flash` models** (1k ctx, no tools); **Gemma4 E2B MTP/DFlash** (FLM supports E4B only: `mtp_draft.cpp:457-460`).

## Suggested order of attack
1. **Day 0 (measure, no code):** run the commands in Part II; get `miss_reason` rates, `first_ms` after idle, `DECPROF` per-phase times, `xrt-smi validate` op/s, `dmidecode`.
2. **Day 1–2 (pure Panda changes):** #2 templates, #3 cache hygiene/re-warm, #6 suspend, #8 early streaming, #7 regex fast path. Expected: Qwen ≈ 6.4 → ~4.5 s, Gemma ≈ 4.0 → ~3.0 s (my compounding of C+G, overlapping, not additive).
3. **Day 2–3 (experiments):** #1 DFlash2 at ≤2–3k with greedy sampling; #11 prefill probe; #12 model bake-off on the 386 eval.
4. **Week 1–2:** #9 Qwen3.5-2B fine-tune; #4 hardware.
5. **Engine track (own FLM build):** #5 + #10 (+ cherry-pick the unmerged 9B-DFlash2 branch's forced-verify block and logits-flush fix).

## Open questions (conflicts between agents / unverified)
1. **Routing vs caching vs DFlash2.** Brief says the app is now routed; C reads `service.rs:402` as `route_tools = ctx < 16384`, i.e. **off at 16k**, with all 78 tools in a fixed order, tools rendered *before* the system prompt. DFlash2 (#1) needs short context; the cache (#3) wants a stable long prefix. Possible reconcile: a *small stable core* (≈2k tok) as cached prefix + a short per-request tail, with DFlash2's drafter seeing the tail. Needs measuring; local work may be ahead of GitHub main.
2. **`say` + forced tool_choice (−40% in brief) vs C's rejection.** Test both on the 386 eval; templating (#2) and `say` interact.
3. **Polish share:** G counts 37% (143/386 prompts); C counts ~9% in eval. Use `rounds.jsonl` from the laptop for real-use mix.
4. **Gemma decode speed** (assumed ~2× Qwen) and Gemma byte counts are from memory of HF configs (HF blocked).
5. Unverified: NPU resume latency; whether FLM aborts generation on client disconnect; whether `continue_final_message` round-trips a partial `<tool_call>`; whether a PATH `flm` wrapper + `flm.prefer_system=true` passes arbitrary flags; Lemonade accepting a custom `model_list.json` entry; NPU+embedding-model sharing; Qwen3.5 converter path for DFlash2 (`convert_dflash2.py` class is named `Qwen38DFlash2`); papers (ToolSpec, OoO-Spec 2608.00814 — not 13519 —, SchemaFill 2610.07086) known only via search snippets; Polish tool-calling benchmarks (none found for any candidate).

---

# Part II — "Measure first" commands (consolidated)

```bash
# Hardware / memory
sudo dmidecode -t memory | grep -E 'Size|Speed|Locator|Configured'        # free slot? real MT/s
sudo xrt-smi validate                                                     # want >= ~75K op/s (issue #625)
lscpu | grep -E 'Model name|Thread|Core'; cat /sys/devices/system/cpu/cpu*/cpufreq/energy_performance_preference | sort | uniq -c
cat /sys/firmware/acpi/platform_profile
# NPU runtime-PM (substitute the NPU's PCI BDF)
cat /sys/bus/pci/devices/<BDF>/power/{control,autosuspend_delay_ms,runtime_status}
# A/B: sudo sh -c 'echo on > /sys/bus/pci/devices/<BDF>/power/control'
# Turbo experiment (root, persists until module reload):
sudo xrt-smi configure --pmode turbo
# THP experiment:
cat /sys/kernel/mm/transparent_hugepage/{enabled,shmem_enabled}
# Host-bound check during decode:
top -H -p $(pgrep -f 'flm.*serve' | head -1)      # a thread near 100% => host-bound
# Per-phase decode profile (FLM stderr, env must reach flm via a lemond drop-in):
#   DECPROF line at qwen3_5vl_npu.cpp:359 incl. lm_wait
# Decode-switch file present?  look for qwen3_5_decode.switches in the FLM model dir; check preemption flag
# DFlash2 retest (systemd drop-in env on lemond, then restart):
#   QWEN35_FALLBACK_CYCLES=0     # never fall back; read speculation_stats / speculation_timing in the log
#   request fields: temperature:0, top_k:1, presence_penalty:0
# Prefix cache: read usage.flm_prefix_cache.{hit,miss_reason} per request; compare with prefix slots off (FLM_DISABLE_PREFIX_SLOTS=1)
# Prefill-continuation probe (G has the exact curl): continue_final_message with tool_choice=auto + tools
```
Decision rule for DFlash2 (B): adopt if decode ≥1.4× faster at the context Panda actually sends and TTFT regresses <0.3 s.
Measure AC vs battery, pmode, `power/control` **one variable at a time** (E §8 has the A/B protocol).

---

# Part II-b — Implementation plans (condensed; full file/function lists in Part III)

**Panda repo** (C, G; do not edit until measured):
- `core/src/tools/mod.rs` (`CONFIRMS`, ~line 185) + `core/src/agent.rs:1337-1360` (`quick_confirm`, currently off for Polish at 1341-1343): add Polish format strings; extend to action/info tools; add `agent.rs` template path for tool results.
- `core/src/agent.rs:813`, `service.rs:663` (`warm()`): re-warm after `remember`/skill save/model swap/idle; `preload()` skip logic.
- `Agent::stream`, `SseParser`, new `Callbacks` hook: surface partial `reply` args (`chat_msg.cpp:20-54` / `chat_parser.cpp:493` already stream argument deltas) and tool chip on name arrival.
- `flm.rs` request builder (~1197): send `temperature:0, top_k:1, presence_penalty:0` for call 1; parse `usage.flm_prefix_cache` into `rounds.jsonl`.
- New regex/slot router module in front of `Agent` (G's 25-line prototype: 9.8% hit, 92% precise); `connect::known_names()` memoized so prompts agree.
- `core/eval/variants.json`: add variants (`fast`, template-all, DFlash-short-ctx, model bake-off).

**FLM engine** (A, B; MIT, rebuildable):
1. Bump pinned xgrammar to ≥ `f294c51` (2026-10-12) for `FindJumpForwardTokens` (`matcher.py:435`).
2. `chat_grammar.cpp` (~1245-1385): add `decode_constraint::jump_forward`.
3. Add n-gram / schema drafter (reference: llama.cpp `speculative.cpp`, `ngram-map`).
4. `qwen3_5vl_speculate_impl.hpp:~483` (`s.df->draft` call): add `speculate_with(last, drafts)` from the existing `speculate_cycle(..., forced)` machinery on `feat/qwen3.5-9b-dflash2`.
5. Wire in `_speculative_generate`; 6. tests. Effort 3–5 days (A). Also patch `modeling_qwen3_5vl.cpp:722-745` to prefill `<think>\n\n</think>\n\n` (A).
6. Cherry-pick from unmerged `feat/qwen3.5-9b-dflash2`: forced verify block (8-token prefills ≈110 ms vs ~1 s), logits-flush fix (0.3–1.4% of replies repeated/skipped 2nd token after prefix resume).
Deployment: systemd drop-in for env; PATH `flm` wrapper + `flm.prefer_system=true` (untested) to run a custom build.

**Qwen3.5-2B fine-tune** (D): LoRA SFT (fp32 LoRA params + fp16 autocast on T4; no 4-bit QLoRA; keep the 386 eval out of training; train on exact production prompt format; Polish in mix) → merge → `llama.cpp convert_hf_to_gguf.py` → `llama-quantize` → FLM `convert.py` → `check_qwen35_family.py` → replace `model.q4nx` in `~/.config/flm/models/Qwen3.5-2B-NPU2` or custom `model_list.json` entry.

---

# Part III — Per-topic reports (full)

Each section below is the unedited agent report (headings demoted one level). Evidence labels in them: [CODE] source read, [ISSUE] GitHub page read, [EST]/MY ESTIMATE, [UNVERIFIED].


---

## A. FastFlowLM internals: decode path, speculation, prefix cache, grammar, Lemonade plumbing

Scope: Qwen3.5-4B (hybrid Gated-DeltaNet) and Gemma 4 E2B on Ryzen AI 5 340 (XDNA2), Linux, FLM main driven by Lemonade.
Trees read: FastFlowLM `cd13ae3f` (main, 2026-12-18, fully unshallowed), branch `origin/feat/qwen3.5-9b-dflash2` `81447a5c`, Lemonade (shallow, 2026-12-18), xdna-driver (2026-12-18), xgrammar (deepened). Paths are relative to `/tmp/claude-0/src/FastFlowLM` unless stated. Nothing was run on hardware; every number is from FLM docs/comments (cited) or marked **MY ESTIMATE**.

Important correction to the brief: the FLM engines and the NPU kernels are open source. `flm-dev-kit/FLM_DLL/detail/*` holds the engine C++ (for example `qwen3_5vl_npu/`, `gemma4e_npu/`, `gemma4e_dflash/`) and `flm-dev-kit/FLM_Xclbin/*` holds the IRON/AIE kernels. Only the compiled `.xclbin`/`.switches` binaries sit in `src/xclbins/`. So engine changes are possible (build: `flm-dev-kit/README.md`, needs g++-13, AVX-512 (Zen5 has it), XRT headers). The prebuilt `src/lib/xrt/*.so` are just checked-in outputs.

---

### 1. Where decode time goes (both models are DRAM-bandwidth-bound)

#### 1.1 Qwen3.5-4B (24 delta-net + 8 full-attention layers)
Shapes from `flm-dev-kit/FLM_Xclbin/Qwen3_5/qwen3_5_decoding/models/qwen3.5-4b.h`: D=2560, 16 q-heads, 4 kv-heads, head_dim 256, MLP 9216, vocab 248320, linear layers 16 qk-heads x128 and 32 v-heads x128, `LAYER_PERIOD=4`, Q4_K weights (`QUANT_TYPE __Q4_K__`).

Bytes streamed per decoded token (MY ESTIMATE, Q4_K = 144 B/256 = 0.5625 B/param):

| part | params | bytes |
|---|---|---|
| MLP 3x2560x9216 x32 layers | 2.27 B | 1.275 GB |
| 24 linear-attn layers (qkv 2560x8192, z 2560x4096, out 4096x2560) | 1.0 B | 0.57 GB |
| 8 attn layers (q+gate 2560x8192, k,v 2560x1024 each, o 4096x2560) | 0.30 B | 0.17 GB |
| lm_head Q4_K 248320x2560 (`lm_head_q4k.xclbin`, v1.0.15+) | 0.636 B | 0.36 GB |
| **weights** | | **~2.37 GB** |
| delta-net state read+write (per layer 32x128x128 fp32 = 2 MiB + conv 49 KB; x24; read and written) | | ~50 MiB x2 |
| full-attn KV: 8 layers x 2 x 4 x 256 x 2 B = 32 KiB per token of context | | 32 KiB x ctx |

FLM confirms the state numbers in `docs/docs/instructions/server/prefix_cache.md` (Qwen3.5-4B/9B: "32 KiB per saved token, 49 MiB fixed per snapshot"), which matches my arithmetic.

Consistency check with the published decode table (`docs/docs/benchmarks/qwen3.5_results.md`, Kraken Point): 15.9 tok/s at 1k = 62.9 ms/token; 9.98 tok/s at 32k = 100.2 ms. Slope = 1.2 ms per 1k of context, FLM's own engine comment says 1.26 ms (`flm-dev-kit/FLM_DLL/detail/qwen3_5vl_npu/qwen3_5vl_speculate_impl.hpp:45-53`: "a cycle takes 93 + 7.95 ms and a step 49 + 1.26 ms per 1k tokens of context", measured on the 4B, Strix Halo). 2.37 GB / 62.9 ms = 38 GB/s effective, which is ~85 % of the user's single-channel DDR5-5600 peak of 44.8 GB/s. At Panda's ~9k context: 62.9 + 8x1.2 = 72.5 ms = 13.8 tok/s, which reproduces the user's measured 13.2 tok/s. So at 9k context: ~2.4 GB weights + 0.3 GB KV + 0.1 GB state, and ~12 % of the step is context-dependent.

Per layer: one 24-layer-type runlist is submitted per token (`qwen3_5vl_npu.cpp:321-324`, `layers_run.execute()`), then the Q4_K lm_head window, then logits sync. Roughly 1.6-2.0 ms per layer plus ~9 ms lm_head (MY ESTIMATE from the byte counts at 38 GB/s). The engine has a profiling build (`-DQWEN35_DECODE_PROF`, prints `DECPROF embed/layers/lm_wait/logits_sync` per token, `qwen3_5vl_npu.cpp:284-367`) if someone wants to measure on the laptop.

Strix Halo plain decode is 20.2 tok/s (qwen3.5_results.md DFlash table) with 4x the DRAM bandwidth of Kraken Point, i.e. the NPU's own fabric tops out near ~48-50 GB/s. **MY ESTIMATE**: a second DIMM (dual channel) lifts the user from ~37 to at most ~48 GB/s effective, so +25-30 % decode (13.2 -> ~16.5 tok/s), not 2x.

#### 1.2 Gemma 4 E2B
Shapes (`flm-dev-kit/FLM_Xclbin/Gemma4/decoding/models/gemma4-e2b.h`): D=1536, 8 q-heads, 1 kv-head, SWA head_dim 256, global head_dim 512, MLP 6144 (double wide on the KV-shared layers, `DOUBLE_WIDE_MLP`), PLI dim 256, vocab 262144, Q4_1 (5 bit/param). Per-layer-input (PLI) projections are BF16 (`gemma4e_npu_def.hpp` `PLI_DTYPE = flm_bf16`). The layer pattern, 35 layers with the last 20 sharing earlier KV, is from `gemma4e_npu_def.hpp` comments; the counts 35/20 are from the HF config (not in this repo, **unverified here**).

Weights per token (MY ESTIMATE): ~1.5 GB (20 shared double-wide layers ~0.8 GB, 15 own-KV layers ~0.35 GB, PLI BF16 ~0.08 GB, lm_head 262144x1536 Q4_1 = 0.25 GB). 22.6 tok/s at 1k (`docs/docs/benchmarks/gemma4_results.md`, Kraken) = 44 ms = ~34 GB/s, same roofline story.

Context cost is higher than Qwen's: 22.6 -> 17.5 (8k) -> 10.1 (32k) tok/s = 44 -> 57 -> 99 ms, slope ~1.8 ms per 1k. KV per token is only 6 KiB (docs: "gemma4-it:e2b 6 KiB per token", 3 global layers own KV; the shared layers re-read them) but the attention kernel is not bandwidth-optimal. At 9k context Gemma E2B is ~58 ms/token (~17 tok/s), Qwen 4B ~72 ms.

Engine structure: `flm-dev-kit/FLM_DLL/detail/gemma4e_npu/gemma4e_npu.cpp:317-399` (`Impl::forward`): host embedding + PLI row (CPU) -> one runlist for all 35 layers -> lm_head run -> `logits.sync_from_device()`. An empty "preload" run is launched after each token so the next token's weights DMA start early (`layer_pre_load`, lines 390-392). Prefill (`_prefill_with_mm`, line ~560-640) runs the 15 own-KV layers over the whole prompt and the 20 shared layers only for the last token (`FLM_GEMMA4E_SHARED`, default on).

#### 1.3 What this implies
Decode time is ~ bytes/token over ~38 GB/s. The only multipliers are: fewer bytes per emitted token (speculation, pruned head), fewer emitted tokens, less context, more DRAM bandwidth. There is no free kernel-level gain left in this layer of the stack; FLM's own recent commits already pushed prefill (df5217ee, see section 6) and the decode lm_head to Q4_K.

---

### 2. Env vars, flags, catalog keys that change speed

#### 2.1 Reachability from Lemonade (answer to "can env vars / per-model options reach FLM?")
- Lemonade builds `flm serve <checkpoint> --ctx-len N --port P --host 127.0.0.1 <flm_args> --quiet` (`lemonade/src/cpp/server/backends/fastflowlm/flm_arg_resolver.cpp:176-198`).
- `flm_args` is a per-recipe option (`--flm-args`, `docs/dev/backends-reference.md:129`; per-model via `recipe_options.json`, `docs/dev/specs/model-management.md:1575`) but is **allow-listed to six flags**: `--pmode --prefill-chunk-len --img-pre-resize --socket --q-len --preemption` (`flm_arg_resolver.cpp:100-123`, max 12 tokens, no quotes). So `--prefix-slots`, `--prefix-cache-mb`, `--prefix-min-boundary`, `--kv-spill-dir`, `--think`, `--model-dir` cannot go through it.
- **Environment variables do reach FLM.** The child is spawned by fork+exec (`lemonade/src/cpp/server/utils/platform/process_linux.cpp:185-210`, `setenv` only adds), FLM's `command.env` is empty (`fastflowlm_server.cpp:~203`), so FLM inherits lemond's environment. lemond is a systemd service (`container_manager.cpp:381` mentions `systemctl restart lemond`), so a drop-in `Environment=FLM_DISABLE_SPECULATION=...` or `QWEN35_FALLBACK_CYCLES=...` works. Needs `systemctl restart lemond`.
- **Wrapper trick for flags:** `flm.prefer_system=true` makes lemond use `flm` from PATH (`fastflowlm_models.cpp:624-650`, default in `resources/defaults.json:28-32`). A PATH `flm` that is a shell script adding `--prefix-slots 16 --prefix-min-boundary 256 ...` before `exec flm-real "$@"` (FLM's own `src/flm-wrapper.sh.in` is exactly such an exec wrapper) gives access to every flag. Untested, but the code path is straightforward.
- Or skip Lemonade for FLM: `flm serve` directly speaks the same OpenAI API.
- Lemonade cannot run a `--model-dir` custom package (no such flag in `flm_arg_resolver`). FLM has no LoRA loader at all (grep for "lora" in src/docs/dev-kit: nothing). A merged-LoRA Gemma has to be a `model.q4nx` made by `flm-dev-kit/FLM_Q4NX_Converter` and either swapped into the model folder or run with `flm serve --model-dir <dir> --family gemma4e --xclbin-folder Gemma4-E2B-IT-NPU2` (`docs/docs/instructions/cli.md:447-468`). `flm pull --force` (which Lemonade issues when not `do_not_upgrade`, `flm_pull_arguments`) would overwrite swapped files.

#### 2.2 Env vars (source-verified; none is a hidden turbo switch)
All QWEN35_* / FLM_GEMMA4E_* names in `flm-dev-kit/FLM_DLL/detail/{qwen3_5vl_npu,gemma4e_npu,gemma4e_dflash}` are kill-switches (`*_NO_*`) for optimizations that are already ON by default, or diagnostics. The ones that can matter:

| var | where | effect |
|---|---|---|
| `FLM_DISABLE_SPECULATION=1` | `common/AutoModel/modeling_qwen3_5vl.cpp:833-840` (also lfm3, qwen4, inkling) | qwen3.5-dflash2 decodes one token at a time with the drafter loaded (A/B tests) |
| `FLM_DFLASH=0` | `modeling_gemma4e_dflash.cpp:19-22` | turns off Gemma4-E4B MTP / Nemotron-Bolt DFlash speculation |
| `FLM_MTP_K` (1..7, default 3) | `gemma4e_dflash/mtp_draft.hpp` | Gemma4-E4B MTP draft length |
| `QWEN35_FALLBACK_CYCLES` (default 8), `QWEN35_FALLBACK_MIN` (default 2.0) | `qwen3_5vl_speculate_impl.hpp:172-173`, logic 45-53 & 692-699 | after N cycles of a reply, if tokens/cycle < max(MIN, (93+7.95k)/(49+1.26k)) the reply drops to one-token decode. At ctx 9k the bar is 2.75 tokens/cycle |
| `QWEN35_FALLBACK_COST="c0,c1,c2,c3"`, `QWEN35_NO_FORCE_BLOCK=1` | only on branch `feat/qwen3.5-9b-dflash2` | per-model cost fit; disable the forced-verify-block prefill |
| `QWEN35_LMHEAD_Q8=1` | `qwen3_5vl_npu.cpp:67-71` | keeps the older 8-bit lm_head (slower; do not set) |
| `FLM_DISABLE_PREFIX_SLOTS=1` | `automodel.cpp:495` | disables prefix cache (comparison only) |
| `FLM_KV_CACHE_BITS=8` | `common/models/README.md:48` | only the corelib "core" backend (dev04 NPUs, Windows-only tested), not the aie2p engines |
| `FLM_BACKEND` | cli.md | selects backend; `core`/`oga-hipep` are not for XDNA2 Linux |
| `FLM_LOG_RAW_OUTPUT`, `FLM_LOG_CONTENT` | server | logging |

`--pmode` is ignored on Linux: `common/npu_device.cpp:124` `(void)power_mode;`; only the Windows branch shells out to `xrt-smi configure --pmode` (lines 81-114). The kernel driver supports the modes (`xdna-driver/drivers/accel/amdxdna/aie2_pm.c:90-130`: LOW=DPM0, MEDIUM=max/2, HIGH=max, TURBO=max + clock-gating off; `DRM_AMDXDNA_SET_POWER_MODE` in `include/uapi/drm/amdxdna_accel.h:1040`). With no QoS hint the solver already picks the max DPM level (`aie2_solver.c:129-132`), so default Linux behaviour is "max DPM, clock gating on". Root `xrt-smi configure --pmode turbo` (disables clock gating) is a cheap experiment; npu6 uses `npu4_dpm_clk_table` (396..1267 MHz npu clock, 792..1800 MHz hclk, `npu4_regs.c:80-90`, `npu6_regs.c:68`). Expected benefit unknown (decode is DRAM-limited), battery cost real. **Unverified.**

#### 2.3 Catalog (`src/model_list.json`) - what the odd keys are
- `*-flash:*` (`gemma4e-flash:e2b/e4b`, `qwen3vl-flash:4b`, `gemma4e-mtp-flash:e4b`, `nemotron3.5-bolt-dflash-flash:e4b`, `hy-mt*-flash`): fixed 1k context, **single-turn, tool calling dropped** (`docs/docs/models/flash.md`, `gemma4-mtp.md`: "Tool calling is not supported (any `tools` field is dropped)", FLM commit 792054cb "refuse forced tool calls"). Flash only speeds prefill ("Decode speed matches the non-flash model", `benchmarks/flash_results.md`). Useless for a 7.4k-token tool prompt.
- `gemma4-mtp:e4b` / `gemma4e-mtp-flash:e4b`: Google's 4-layer MTP assistant (`Gemma4-E4B-MTP-NPU2`, 159 MB) for **E4B only**. Drafting only while the prefix is <= 1024 tokens (`mtp_draft.hpp:26` `kMaxAssistantContext = 1024`; the shared-KV snapshot is capped), so at Panda's 9k context it falls back to plain E4B decode (doc table: turn 3 with 1,964 tokens = 1.00x). Measured 1.6-2.2x at <1k context (tool call get_weather: 31.5 vs 14.4 tok/s).
- `nemotron3.5-bolt-dflash:e4b`: E4B-sized (8B+0.36B), tool calling OK, DFlash with a 5-layer draft; at 8k context `flm bench` 21.9 vs 11.1 tok/s, at 16k 11.0 vs 9.5 (`benchmarks/nemotron3.5-bolt-dflash_results.md`). 8.5 GiB package + 0.25 GiB draft; it is a Nemotron fine-tune of Gemma-E4B, not Panda's LoRA.
- `qwen3.8-mtp:27b`, `qwen3.8-dflash2:27b`: 27B, 16.8 GB footprint, default ctx 4096. Irrelevant for 16 GB RAM. There is **no Qwen3.5 MTP**; the only Qwen3.5 speculative variant is `qwen3.5-dflash2:4b` (and `:9b` on an unmerged branch).
- `lfm3-dspark:1.7b`: LFM3 1.7B + 0.3B DSpark draft, 2.0x mean on Strix Halo (`benchmarks/lfm3_results.md`), but the base model scored 31/80 on the user's eval.
- `qwen4*`, `qwen3.6-moe`, `inkling-2*`, `hy-memory`, `step3.5-flash` etc.: 17-35 GB, not loadable in 16 GB (Inkling doc: "needs about 20 GB... 64 GB or more").
- **There is no E2B verify kernel, no E2B MTP/DFlash package, and no E2B speculative engine.** `src/xclbins/Gemma4-E2B-IT-NPU2/` has no `verify.xclbin` (E4B-MTP, Nemotron-DFlash and LFM3 do; `ls src/xclbins/*/`). The sources do have an E2B variant of the 8-row verify layer (`flm-dev-kit/FLM_Xclbin/Gemma4/verify_decoding/models/gemma4-e2b.h`), and Google published `google/gemma-4-E2B-it-assistant` (HF page, found via web search), so a port is conceivable, but it is weeks of kernel work plus the 1024-token window limit.
- Catalog keys that affect behaviour: `default_context_length`, `max_prefill_len` (4096 = prefill chunk), `flm_min_version`, `residency_peak_mib`, `tools`, `tool_image_layout`. None changes decode speed.

#### 2.4 Sampler defaults that interact with speed (important)
- `docs/docs/instructions/server/request_parameters.md:74-84`: with no sampling fields the model defaults apply, and **`qwen3.5:*` and `qwen3.5-dflash2:*` load with `presence_penalty = 1.5`**. Sampler defaults are `top_k 40, top_p 0.9, temperature 0.8` (`include/modules/sampler.hpp:27-30`). Panda sends only `temperature` (0.2) and sometimes `tool_choice` (`core/src/flm.rs:201-205`), so Qwen runs with presence_penalty 1.5 and top_k 40.
- Greedy shortcut: `top_k == 1` (or temperature 0) takes `sample_greedy` argmax (sampler.hpp:137-146), avoiding vocab-sized partial sorts/softmaxes (CPU, ~1-2 ms/token **MY ESTIMATE**, 248k-262k logits).
- For DFlash2 the greedy/penalty-free/constraint-free request lets the engine take argmax itself; any penalty, sampling or grammar installs a per-row `chooser` that converts every verify row's 248k logits to float and samples on CPU (`modeling_qwen3_5vl.cpp:858-889`, `speculate_impl.hpp:646-653`, `lm->logits()` on demand). Docs state it explicitly (`request_parameters.md:47,110`). So for Qwen send `temperature:0, top_k:1, presence_penalty:0` where accuracy allows. With `tool_choice` set the chooser path is unavoidable; that is the price of guaranteed-valid calls.
- A presence penalty of 1.5 on tool-call JSON/XML is also an accuracy hazard; FLM suppresses penalties inside grammar spans only when a grammar is active (`decode_constraint::penalty_free`, `chat_grammar.cpp:1355+`).

---

### 3. The think-off preamble costs Qwen 4 decode steps per call (new finding)

`src/common/AutoModel/modeling_qwen3_5vl.cpp:722-745` (plain path, thinking off): FLM trims the last 4 prompt tokens (`<think>\n\n</think>\n\n`; `include/AutoModel/modeling_qwen3_5vl.hpp:144-146` `prompt_trim_tokens` = 4 when thinking is off) and then feeds them to the engine as **four separate `lm_engine->forward()` calls** (think_start, 271, think_end, 271), discarding the prefill's own sampled token. Each is a full decode step. The reason is prefix-cache alignment: the next turn's rendered history drops the think block, so the snapshot must end before it.

Cost: 4 x (63-76 ms) = **0.25-0.30 s per model call**, ~2.1 calls/request -> **0.5-0.65 s per request, ~8-10 % of the 6.4 s Qwen figure (MY ESTIMATE)**. Gemma does not pay this: its empty thought channel is part of the prefill (`modeling_gemma4e.cpp:705` "generate() does not feed that channel").
- DFlash2 path (`modeling_qwen3_5vl.cpp:897-919`) feeds the 4 tokens as one `lm_engine->prefill(preamble)` (mm-prefill floor, FLM says ~1 s "at any length" on 9B in the comment at `qwen3_5vl_npu.cpp:840` of the branch, so likely several hundred ms on 4B). This is a reason the user's DFlash2 run was slower overall.
- On the unmerged branch (commit 84acd72c): text prefills of <= 8 tokens run as one "forced verify block" (~110 ms on 9B) via `spec_force` (branch `qwen3_5vl_npu.cpp:842-845`, `qwen3_5vl_speculate_impl.hpp:893-915`). That fixes the DFlash-path preamble and tiny tails; it is also the primitive for jump-forward (section 5).
- Fix options: (a) FLM patch: prefill the whole prompt including the 4 tokens and take the prefix snapshot at len-4 inside the prefill (needs `_prefix_insert` changes; effort M, works only after rebuild). (b) Client-side today: `POST /v1/completions` with the pre-rendered prompt including `<think>\n\n</think>\n\n` goes through `_shared_generate` (`modeling_qwen3_5vl.cpp:669-671`, `text_completion`), no preamble. Panda would have to render the Qwen template and parse `<tool_call><function=..>` itself, and loses FLM's grammar guarantee (chat endpoint only). `/apply-template` exists on FLM (`model_capabilities.md:82`) but Lemonade may not proxy it (unchecked).

---

### 4. Prefix cache and DFlash2

Defaults and mechanics: `docs/docs/instructions/server/prefix_cache.md`, code `common/prefix_slot_cache.cpp`, `include/prefix_slot_cache.hpp`, `include/prompt_reuse.hpp`, `include/prompt_cache.hpp`; slots default 8 (max 32), 4096 MiB, `--prefix-min-gain 128`, `--prefix-min-boundary 512` (a shared start snapshot is saved at the end of system+tools when >= 512 tokens). Qwen3.5-4B: 32 KiB/token + 49 MiB fixed per snapshot; Gemma E2B: 6 KiB/token + 6 MiB (docs table). Doc: Qwen3.5-4B 14k-token prompt 26.4 s cold vs 2.0 s cached.

Things that matter for Panda:
1. **Exact token prefix from the start.** Tool lists in a different order or any early difference kills reuse (doc "Limits": "tools listed in a different order ... breaks the match at that point"). Panda routes "core + keyword groups", so every distinct group set is a different prefix. Keep core tools first in a fixed order, append groups after, put per-request data last, and keep the number of distinct system+tools prefixes <= ~6 so the 8 default slots (each ~240 MB at 7.4k tokens on Qwen: 49 MiB + 7.4k x 32 KiB) do not thrash.
2. **Gemma cannot resume mid-prefix.** Sliding-window layers keep a state that cannot be rewound, so a saved prompt is resumed only if the new prompt starts with ALL of it, otherwise it falls back to the system+tools boundary snapshot (doc "Limits": "Models with a sliding window..."). Practical meaning: call 2 of a request (same prompt + tool call + result) resumes from the call-1 end snapshot fine; changing routed tools between requests costs a full prefill for Gemma.
3. A resumed snapshot re-reads the last generation prefix; "a repeated identical request does not resume at its full length".
4. **Answers differ slightly from a cold run** (doc: ~1 in 5 greedy answers on Qwen3.5 differ in wording). Not a bug but explains eval noise.
5. **DFlash2 interaction (new):** the drafter only sees hidden-state taps (`TAP_LAYER = {1,9,16,23,28}`, 2048-position window) for rows that were actually prefilled in this request (`qwen3_5vl_speculate_impl.hpp:255-285`). `write_state()` (used when a prefix snapshot is restored) ends with `spec_forget(current_context_length, true)` (`qwen3_5vl_npu.cpp:760`), which resets the drafter and sets the tap window to start at the resume point. So after a prefix-cache hit the DFlash2 drafter is blind to the cached 7k-token system+tools block (it never sees the tool names/schemas it should copy), and only has the new user turn's taps. Expect lower acceptance on tool calls than FLM's benchmark (which uses short fresh prompts). A fix is an engine change: also save/restore taps (or the drafter KV) in the snapshot (`read_state`/`write_state`, ~100 LOC, plus 5 taps x 2560 x 2 B = 25 KiB per token, 2048-token window = ~50 MB per snapshot).
6. DFlash2 verify cost grows with context faster than plain decode: cycle = 93 + 7.95 ms per 1k ctx, step = 49 + 1.26 ms per 1k (speculate_impl.hpp:45-53, Strix Halo). Break-even tokens/cycle: 1.9 at 0-1k, 2.1 at 2k, ~2.75 at 9k. FLM's own doc: "at 8k tokens of context ... from 8k to 16k expect about 0.93x to 1.2x" (`qwen3.5_results.md` DFlash notes). This fully explains the user's 8.0 s vs 7.2 s at 9k context. FLM measured tool-call prompts at 2.12x (20.2 -> 42.8 tok/s) at short context. Cycle composition: draft ~13-14 ms, verify layers ~66.6 ms at 1k (commit df5217ee), rest lm8/commit/extend (commit 6ac71d95 message: draft "14.3 ms per draft at ctx 227", "8-row verify is 3.45x one decode token" before the later optimisations).

---

### 5. Grammar / structured output / forced tokens, and drafting inside FLM's verify pass

#### 5.1 What already exists (all in main)
- `tool_choice` (`auto|none|required|{function}`), `parallel_tool_calls`, `response_format` json_object/json_schema, all via xgrammar structural tags: `src/common/chat/chat_constraint.cpp:225-301` (request parsing, `chat_make_constraint`), `chat_grammar.cpp` (1599 lines; per-format tags at 940-1000: Qwen XML `<tool_call>\n<function=NAME>\n<parameter=K>...`, Gemma4 `<|tool_call>call:NAME{...}<tool_call|>`; schemas are strict by default, `structured_output.md`). Docs: `docs/docs/instructions/server/structured_output.md`.
- Decode loop integration: `include/chat/decode_constraint.hpp` (`fill_mask`, `accept`, `accept_forced`, `rollback(n)`, `penalty_free`), `xgrammar_constraint` at `chat_grammar.cpp:1245-1385` with `MAX_ROLLBACK = 8` (matches 8 verify rows). `AutoModel::_sample` masks logits before sampling (`automodel.cpp:969-1062`); `_sample_draft` / `_sample_row` sample each verify row under the mask and stop at the first mismatch (`automodel.cpp:1093-1124`); `_force_token` advances the grammar with a token the model was made to emit (`automodel.cpp:1137-1156`). Forced tokens are used today only for the think preamble.
- Per-token cost: mask computed on CPU before each sample, "a small, fixed cost" (`structured_output.md` Performance). Per request: grammar compile, scales with schema size; the grammar engine is built once per model (~0.3 s). 78 schemas (7.4k tokens) as a structural tag could cost noticeably per request; xgrammar's `GrammarCompiler` caches compiled grammars by key (default on), so an identical tool list should hit the cache. **Not measured; check the `[FLM]` log timing.**
- Not present: no jump-forward / forced-token appending without decoding. grep for `JumpForward` in FLM: nothing. FLM's pinned xgrammar (`third_party/xgrammar` @ `97787376`, 2026-09-22) predates `GrammarMatcher::FindJumpForwardTokens()` (xgrammar commit `f294c51`, 2026-10-12, "Add jump-forward tokens while preserving accepted boundaries (#980)", header `include/xgrammar/matcher.h:152-163`); the older `FindJumpForwardString()` exists since 2025-04 but returns a string (retokenisation needed). Note the xgrammar doc: tokens "may differ from model tokenization".
- Guarantee caveat: "With `ignore_eos`, tool_choice and response_format constrain only until the grammar would end" (request_parameters.md:47).

#### 5.2 Which engines can verify externally supplied tokens today
| engine | external-draft entry point | status |
|---|---|---|
| `gemma4e_dflash` (E4B only) | **already split**: `dflash_draft` / `dflash_verify(last, drafts, n)` / `dflash_commit(n_keep)` (`include/models/gemma4e_dflash/flm/aie2p/gemma4e_dflash.hpp:134-160`), driven by `Gemma4e::_speculative_loop` (`modeling_gemma4e_dflash.cpp:66+`). Swapping in your own drafts is ~30 LOC | not usable for E2B |
| `qwen3_5vl_npu` (Qwen3.5-4B-DFlash2) | `speculate(last, max_draft)` drafts internally. No public "verify these tokens". But the branch adds `speculate_cycle(..., const std::vector<int>* forced)` and `spec_force(ids)` (verify an externally given block of up to 8 tokens and commit it all) | one small step from external drafts, see 5.3 |
| `gemma4e_npu` (E2B, plain) | no verify kernel (no `verify.xclbin`). Only `prefill(ids)` | forced tokens only via normal prefill (floor ~0.2-0.3 s) |
| `lfm3_npu` (dspark), `qwen3_8mtp_npu`, `qwen4_moe_npu`, `inkling2_npu` | own drafters | not relevant |

#### 5.3 Steps to add grammar jump-forward + PLD drafting to Qwen3.5-4B-DFlash2 (exact, file by file)
Idea: treat grammar-forced text and prompt n-grams as draft tokens in the existing 8-row verify. Because the verify rows are still sampled under the grammar mask by the existing chooser, output distribution is unchanged (a non-canonical forced tokenisation is simply rejected at that row; no accuracy risk, only a wasted cycle). Break-even is ~1.5-2.5 accepted tokens per cycle (section 4.6) and a no-drafter cycle is ~14-20 ms cheaper than a DFlash2 cycle (MY ESTIMATE from the cycle breakdown).

1. xgrammar: bump `third_party/xgrammar` to >= `f294c51` (`FindJumpForwardTokens() const`, `matcher.h:163`). Check `src/cmake` xgrammar target still builds.
2. `include/chat/decode_constraint.hpp`: add `virtual std::vector<int> jump_forward(int max_tokens) { return {}; }`; implement in `xgrammar_constraint` (`chat_grammar.cpp` ~1320) as `matcher_.FindJumpForwardTokens()` truncated to `max_tokens` (do not accept them; verify will `accept`). Must respect `failed_`, the reasoning-grammar fallback, and `MAX_ROLLBACK = 8`.
3. PLD source, new helper in `common/AutoModel/` (e.g. `ngram_draft.hpp`): suffix-match the last 2-3 generated tokens in `AutoModel::token_history` (prompt + reply) and propose the following up to 7 tokens; additionally index tool-name / parameter-key / enum-value token sequences from the request's `tools` (tokenised via `encode_text`) so a typed prefix of a tool name proposes its tail. Most of this is already covered by (2) when `tool_choice` is `required`/function (names are deterministic after a few tokens). PLD mainly helps argument values copied from the user message.
4. Engine (open source): in `flm-dev-kit/FLM_DLL/detail/qwen3_5vl_npu/qwen3_5vl_speculate_impl.hpp` add a non-virtual method, e.g. `std::vector<int> qwen3_5vl_npu::speculate_with(int last_token, const std::vector<int>& drafts)`. Implementation = `speculate_cycle()` with the draft stage replaced: set `blk = {last_token, drafts...}` and `k = drafts.size()`, skip `cold_draft` + `s.df` extend/draft (the `if (forced)` branch at ~line 481 of the branch file already does this), but keep the normal accept loop (`chooser`/argmax compare against `blk[j+1]`, lines ~640-655) instead of `out = *forced`. Keep the commit/replay job and tap capture so the drafter can resume later. Declare in `include/models/qwen3_5vl/flm/aie2p/qwen3_5vl_npu.hpp` **non-virtual** (the vtable ABI warning in `include/causal_lm.hpp:70-85`: all engine `.so` must be rebuilt together). Rebuild with `flm-dev-kit/FLM_DLL/build_qwen3_5vl.sh`; no xclbin changes.
5. Frontend: in `Qwen3_5VL::_speculative_generate` (`modeling_qwen3_5vl.cpp:842-1058`), before `engine->speculate(...)` (line ~990), build `drafts = constraint->jump_forward(7)`, extend with PLD up to 7, and call `engine->speculate_with(...)` when `drafts.size() >= 2` (tunable), else fall back to `engine->speculate(...)` (DFlash2) or plain `forward()`. Wire the `chosen`/`chooser` and `consume()` bookkeeping exactly as for `speculate()` (the committed tokens must equal `chosen`; see the guard at lines 991-1000). Keep `qwen3.5-dflash2:4b` as the model tag (needs its 0.5 GB drafter package loaded because `spec_force_fits` requires `s->df`; the drafter is simply not run in these cycles). Also port the branch's short-prefill forced block (commit 84acd72c) and the logits flush fix (b65dc36f, "~0.3-1.4 % of replies repeated or skipped their second token after a prefix-cache resume") or rebase on that branch.
6. Apply the same idea to `Gemma4e::_speculative_loop` for E4B-DFlash only (not Panda's E2B).
7. Tests: `src/test/` has per-model harnesses; add a greedy equivalence test (forced/PLD drafts vs `FLM_DISABLE_SPECULATION=1` bit-compare, as FLM does) and a tool-call replay.

Effort estimate (MY ESTIMATE): 3-5 engineer-days incl. rebuild and numerics checks, for someone who can build the dev-kit; xgrammar bump + `jump_forward` is ~0.5 day, `speculate_with` ~1 day, frontend ~1 day, PLD ~0.5 day, validation the rest.

Expected benefit, Qwen3.5-4B at ctx c (MY ESTIMATE using FLM's cost model; Strix Halo constants, scale by 13.2/20 for this laptop): a Qwen tool call `<tool_call>\n<function=NAME>\n<parameter=K>\nV\n</parameter>\n</function>\n</tool_call>` has ~40-55 % forced tokens (opener ~3, name tail 1-3, `>\n<parameter=`, key, closing ~8). With ~8 free segments per call, cycles ~8-10 for ~45 tokens (4.5-5.5 tok/cycle), no drafter:
- ctx 2k: cycle ~109-15 = ~95 ms vs plain step 51.5 ms -> 47 tok/s vs 19.4 = **~2.4x on the tool-call tokens**;
- ctx 9k: cycle ~165-15 = ~150 ms vs step ~60 ms; 5 tok/cycle -> 33 tok/s vs 16.7 = **~2.0x**; at 3 tok/cycle only 1.2x.
It beats vanilla DFlash2 when the grammar knows more than the drafter (names/keys), and the drafter-blindness after prefix hits (section 4.5) goes away for the forced part. It cannot help free-text values or the reply call (call 2) much; for call 2, PLD from the tool result is the only draft source.

#### 5.4 Cheap variants that need no engine change
- **Prefill-forcing instead of decode-forcing:** a known tool-call prefix (when Panda's router already knows the tool, or with `tool_choice:{function}`) can be sent as the assistant's partial turn with `continue_final_message: true` (FLM extension, `request_parameters.md:208-252`, `chat_continue.cpp`): those tokens go through batched prefill (~1 ms/token at ~900 tok/s) instead of ~63-75 ms/token decode. Caveats: the Qwen template rewrites the final assistant message, in which case FLM throws "this template rewrites the final assistant message" (`chat_continue.cpp:54-56`); Gemma/Qwen behaviour not tested; Panda must stitch the prefix back into the parsed call.
- For plain Gemma E2B, forced runs shorter than ~6 tokens do not pay for the prefill floor (0.2 s for 64 tokens on the flash variant, `flash_results.md`, vs 44-58 ms per decode step), so jump-forward via `prefill()` is only worth it for >= 8-token forced runs (e.g. closing sequences). **MY ESTIMATE**, small gain.

---

### 6. Commit history around df5217ee and the unmerged branch

`df5217ee` (2026-12-13, PR #1373, "qwen3.5:4b / qwen3.5-dflash2:4b: prefill to 40% roofline (1k 608->353 ms, 2k 1179->670 ms)"; v1.0.17 line). All of it is prefill and verify-kernel work; decode (plain) unchanged ("Decoding speed is unchanged", `qwen3.5_results.md`). Content: drafter prompt prime moved onto the prefill matmul context (1k prime 166 -> 19 ms), residual add fused into norm pack, GDN verify limb split (verify layers 76.1 -> 66.6 ms/cycle at 1k), bf16 silu/l2 norm in verify conv, Gram-based GDN step 3, bfp16 chunked attention, `mm_acc16s` shared dequant, conv1d in qkv epilogue, overlap of next layer's work, and many `QWEN35_NO_*` kill switches. Published after it: prefill 2.27k tok/s at 1k and TTFT 0.45 s at 1k on Strix Halo (docs); the user measured 920-1340 tok/s on Krackan with a battery profile.
Earlier: `6ac71d95` (#1240) introduced qwen3.5-dflash2:4b ("8-row verify is 3.45x one decode token, so a 4B DFlash2 tag would not be faster" before optimisation; draft 13-14 ms; drafter shares the verify hw context to avoid 4.4 ms switch cost); `2c968aed` seeded requests speculate deterministically.
Newer on main (past df5217ee): `ed776441` prefix cache "end_snapshots false" for shared-head-only models, `07be6d57` `--kv-spill-dir`, `cf0f5905` Qwen tool-result images, `792054cb` flash models refuse forced tool calls, `7945ccf0` never free an NPU run whose wait failed.

Unmerged `feat/qwen3.5-9b-dflash2` (17 commits ahead of main, merge commits only on 2026-12-18; cherry-pick-able): adds `qwen3.5-dflash2:9b` (SpaceB Lab DFlash 2, 6-layer draft; 2.0x average, 1.46x on tool calls; 3.3x math, on Strix Halo), engine shapes now taken from the draft package, 9B verify kernels; plus changes that matter for 4B too (commit 84acd72c): **text prefill of <= 8 tokens runs as one forced verify block** (~110 ms on 9B vs ~1 s mm-prefill floor; `QWEN35_NO_FORCE_BLOCK=1`), per-model fallback cost (`QWEN35_FALLBACK_COST`), "think preamble is now computed by the verify kernels" (4B decodes ~3 % faster on their mix), zeroing of attention rows moved off the cycle; b65dc36f flush the forced block's logits (fixes 0.3-1.4 % of replies repeating/skipping their second token after a prefix-cache resume); eb9ed1bb fallback bar a little under break-even (`c0 135, floor 1.45`). Also on the branch: auto-route tiers include `qwen3.5-dflash2:9b`. Related unmerged refs seen with `git ls-remote`: `pressure/issue1548-qwen35-dflash2-4b` (CI soak of 4B DFlash2, issue #1548, 1800 s), `pressure/qwen3.5-dflash2-9b`, `fix/spec-decode-ctx-cap`, `feat/mtp-logprobs`, `feat/qwen3.8-mtp-speculative-sampling`, `tool-json-issue`, `feat/kv-spill-dir` (merged as 07be6d57). `fix/spec-decode-ctx-cap` and `tool-json-issue` have 0 commits ahead of main (already merged).

---

### 7. Ranked levers (this laptop; baseline Qwen 6.4 s/req, Gemma 4.0 s/req, ~70 output tokens, ~2.1 calls)

| # | Lever | Expected gain (math) | Accuracy risk | Effort | Today? |
|---|---|---|---|---|---|
| 1 | **Shrink context 9k -> ~2-3k** (route/trim tools, two-stage router -> small schema set). Decode per token: Gemma 58 -> ~48 ms (-18 %, -0.75 s/req), Qwen 72.5 -> 65 ms (-10 %, -0.5 s/req). Also makes DFlash2 viable again: break-even 2.75 -> ~2.0 tokens/cycle (section 4.6) and cuts prefill | routing misses | M (Panda side) | yes |
| 2 | Qwen: drop the 4-forward think-off preamble (section 3): -0.5..-0.65 s/req (~8-10 %) | none (same tokens) | M (FLM patch) or M (client-side /v1/completions, loses grammar) | needs rebuild or Panda template rendering |
| 3 | DFlash2 only at <= ~3k ctx, with `temperature:0, top_k:1, presence_penalty:0` where possible: FLM measured tool calls 2.12x (20.2 -> 42.8 tok/s) at short ctx; at 9k it is 0.9-1.0x (user's 8.0 vs 7.2 s). Prefix-cache drafter blindness (section 4.5) may reduce acceptance | greedy/penalties change; verify exactness is preserved | S to try | yes (`qwen3.5-dflash2:4b`) |
| 4 | External drafts: grammar jump-forward + PLD in the verify pass (section 5.3): ~2.0-2.4x on the tool-call tokens, ~1.3-1.5x over vanilla DFlash2 at 9k (MY ESTIMATE) | none (exact under grammar mask) | M-L (3-5 days) | no, needs FLM rebuild |
| 5 | 2nd DIMM (dual channel): +25-30 % decode on both (NPU fabric ceiling ~48 GB/s vs ~37 now; derived from Strix Halo 20.2 vs Kraken 15.9 tok/s) | none | hardware | yes |
| 6 | Send explicit `presence_penalty:0, top_k:1` to Qwen on non-grammar calls: ~1-2 ms/token CPU (MY ESTIMATE, 1-3 %), avoids the chooser path | greedy vs 0.2 temp, penalty change | S | yes |
| 7 | Keep tool-list prefix byte-identical/ordered, <= ~6 distinct prefixes (8 slots default); Gemma needs whole-prefix match | none | S | yes |
| 8 | Static lm_head vocabulary prune for Polish+English tool use (~32k tokens of 248k/262k): lm_head is ~15 % of bytes/token; -11-12 % decode (MY ESTIMATE: Qwen 358 MB -> ~46 MB = -8 ms of 72; Gemma 252 -> ~31 MB = -5.5 ms of 44) | rare-token output (emoji, other scripts) | L (converter + engine id remap; DFlash2 already has `draft_vocab.txt` machinery) | no |
| 9 | `xrt-smi configure --pmode turbo` as root (FLM ignores `--pmode` on Linux, `npu_device.cpp:124`) | unknown, likely small (DRAM-bound), battery cost | none | S | try |
| 10 | Model alternatives to evaluate: Qwen3.5-2B (Kraken 28.9 tok/s @1k, 25.3 @8k vs Gemma E2B 22.6/17.5 and Qwen-4B 15.9/14.0, `qwen3.5_results.md`): at 9k context it is ~1.5x Gemma-E2B speed; Qwen3.5-0.8B 36.5 @8k; E4B+DFlash (`nemotron3.5-bolt-dflash:e4b`, 21.9 tok/s @8k, tool calling, 9 GB). Accuracy unknown for Panda | needs eval | M | yes (tags exist) |
| 11 | Gemma E2B speculation (port E4B 8-row verify kernel to E2B + Google E2B MTP assistant + engine, 1024-token drafting window) | exact | XL | no; MTP's 1024-token window already defeats it at 9k |
| 12 | `--prefill-chunk-len` (allowed through Lemonade `flm_args`) | prefill only; default 4096 = model max | none | S | low value |

Not levers (checked): flash models (no tools, 1k ctx, decode unchanged), Gemma4 MTP (E4B only, <= 1024 tokens), Qwen3.8 MTP/DFlash (27B), `--kv-cache-bits` (core backend only), `QWEN35_*` switches (all are "disable an existing optimisation"), LFM3-dspark (accuracy).

### 8. Could not verify / assumptions
- No hardware runs. All speeds are FLM-published (Kraken/Strix Halo) scaled to the user's measured 13.2 tok/s.
- Gemma E2B layer counts and per-layer parameter counts are from the HF config as I remember it, not from this repo; the byte estimate (~1.5 GB) is therefore ~10 % uncertain. The per-token KV figures (6 KiB) come from FLM docs.
- HF/ModelScope are blocked in this sandbox (403), so model `config.json` files were not read.
- Lemonade env inheritance and the `prefer_system` wrapper were derived from code, not tested. `/apply-template` pass-through in Lemonade not checked.
- xgrammar compile-cache behaviour for the 78-tool structural tag not measured.
- The claim that prefix-resume blinds the DFlash2 drafter is from code reading (`spec_forget` in `write_state`); acceptance impact not measured.


---

## B. Speculative decoding on a bandwidth-bound XDNA2 NPU, batch 1, tool-call JSON (Panda)

Date 2026-12-19. FLM tree: /tmp/claude-0/src/FastFlowLM, single shallow commit `cd13ae3` (no history available; "src/" below = FastFlowLM/src, "dk/" = FastFlowLM/flm-dev-kit/FLM_DLL/detail). llama.cpp: /tmp/claude-0/src/llama.cpp `e922afc`.
Tags: **[SRC]** = read in code/docs, **[WEB]** = web search snippet only (arxiv.org / ai.google.dev fetches were blocked by the sandbox: "arxiv.org has to be allowed in the session network settings"; paper numbers below are from search snippets, NOT verified against the PDFs), **[EST]** = MY ESTIMATE with math.

### 0. TL;DR

1. FLM already ships a Qwen3.5-4B drafter (`qwen3.5-dflash2:4b`, DFlash2, 5 layers, Q4_K, 561 MiB) and it is the ONLY spec path usable for Panda's Qwen track. The Gemma path is a dead end for E2B: FLM's Gemma4 MTP assistant is **E4B-only in the engine** (`dk/gemma4e_dflash/mtp_draft.hpp:27` `kBackboneHidden = 2560`; `mtp_draft.cpp:457-460` throws "MTP assistant requires a Gemma4-E4B package"; `mtp_draft.hpp:139` refuses if target.D != 2560), has a hard **1024-token drafting window** (`mtp_draft.hpp:26`), and the `-flash` variant drops `tools`. Not usable with a 7.4k-token tool prompt or with our E2B LoRA.
2. **Why DFlash2 lost at 9k is mostly arithmetic, and it is fixable by shrinking context**. FLM's own cost model (`dk/qwen3_5vl_npu/qwen3_5vl_speculate_impl.hpp:45-53`): verify cycle = 93 + 7.95 ms per 1k ctx; plain step = 49 + 1.26 ms per 1k ctx. Break-even tokens/cycle: 2.01 @1k, 2.12 @2k, 2.31 @4k, 2.65 @8k, 2.73 @9k, 3.18 @16k. Tool calls on short prompts reach ~4.3 tok/cycle (2.12x). At 9k our measured 8.0 s vs 7.2 s (0.9x) implies only ~2.5 tok/cycle - the draft is starved of context (cold after prefix-cache hit, 2048-row window, schema text outside window).
3. **Expected result at <=2k ctx: ~1.7-2.1x decode, i.e. call-1 (≈70 tok) from ~5.3 s to ~2.6-3.2 s on battery** [EST]. That alone is worth ~2-2.7 s/request of the 6.4 s.
4. Training-free schema/PLD drafting (ToolSpec arXiv 2604.13519, OoO-Spec 2608.00814, SchemaFill 2610.07086) maps well onto FLM because the verify pass is a fixed 8-row pass: unused draft rows are free. But FLM has no hook for external drafts; the engine is open source in flm-dev-kit and rebuildable, effort = medium-high.
5. EAGLE-3 / Medusa / lookahead: no FLM engine support at all; only DFlash(2)/DSpark/MTP (and per-model drafts) exist. Don't chase.

### 1. What FLM actually ships (catalog `src/model_list.json`)

| catalog key | main | drafter pkg | ctx/limits | notes |
|---|---|---|---|---|
| `qwen3.5-dflash2:4b` (l.1275) | Qwen3.5-4B (`xclbin_folder` Qwen3.5-4B-NPU2) | `Qwen3.5-4B-DFlash2-NPU2`: dflash_weight.q4nx + draft_vocab.txt, 561 MiB, 5 layers, Q4_K, 64k draft vocab | default ctx 32768, tools:true, flm_min_version 1.0.15 | docs/docs/models/qwen.md:500-543 |
| `qwen3.8-mtp:27b` / `qwen3.8-dflash2:27b` | Qwen3.8-27B | native MTP head / z-lab DFlash2 2B | 27B does not fit 16 GB | n/a for us |
| `gemma4-mtp:e4b` (l.981) | Gemma4-E4B | `Gemma4-E4B-MTP-NPU2` (159 MB, 4-layer BF16 shared-KV assistant, ~80M params) | tools:true, drafting window 1024 | docs/docs/models/gemma4-mtp.md |
| `gemma4e-mtp-flash:e4b` (l.1019) | Gemma4-E4B | same pkg | ctx fixed 1024, no `tools` key, tools dropped | single-turn only |
| `nemotron3.5-bolt-dflash(-flash)` | Gemma4-E4B-based Nemotron | NVIDIA DFlash draft | | benchmarks/nemotron3.5-bolt-dflash_results.md |
| `inkling-2-dflash2`, `qwen4-dflash2`, `lfm3-dspark` | big MoE / LFM3 1.7B | DSpark (DFlash+Markov head) | | LFM3-1.7B DSpark exists (docs/models.md:39) - not tested by us; LFM3 accuracy 31/80 anyway |

There is **no** `gemma4e-mtp-flash:e2b`, no E2B MTP/DFlash entry, no Qwen3.5-9B / 2B / 0.8B drafter. Q: "gemma4e-mtp-flash?" -> E4B only [SRC model_list.json:1019-1055].

Note: Google does publish `gemma-4-E2B-it-assistant` (4-layer MTP drafter; [WEB] ai.google.dev/gemma/docs/mtp/mtp; community GGUF srmiles/gemma-4-E2B-it-assistant-GGUF) and the FLM converter even claims E2B support (`flm-dev-kit/FLM_Q4NX_Converter/convert_gemma4_mtp.py:4` "google/gemma-4-{E2B,E4B}-it-assistant -> mtp_weight.q4nx"; `q4nx/models/gemma4_mtp.py:7` hidden 1536 for E2B). But the runtime engine rejects it (above) and the verify/lm_head_8 xclbins are only shipped for E4B (`src/xclbins/Gemma4-E4B-MTP-NPU2/{verify,lm_head_8}.xclbin`; E2B folder not checked for these [could not fully verify]). `gemma4e_dflash_sequence.hpp:66` has `e2b_rtp_addresses`, so E2B plumbing exists in the base engine, but the E2B verify kernel is not evidenced. => Gemma-E2B spec = requires AMD to ship it. Flag as "ask upstream".

### 2. Terminology (what the names mean)

- **DFlash** (arXiv 2602.06036, z-lab, ICML 2026 [WEB]): a *block-diffusion* drafter. One small multi-layer non-causal transformer, conditioned on hidden states tapped from several target layers (fused by an `fc`), receives `[last_token, MASK x7]` and emits all 7 draft tokens in ONE forward pass (vs EAGLE-3: 1 layer, autoregressive, k passes). FLM implementation: taps from target layers (Qwen3.5: layers 1,9,16,23,28 -> T0..T4, `dk/qwen3_5vl_npu/qwen3_5vl_speculate_impl.hpp:38-41`; Gemma: 5,11,17,23,35, `dk/gemma4e_dflash/README.md` cycle section), drafts = argmax of target lm_head on the block rows.
- **DFlash2** (inco.ai/blog/dflash2 per llama.cpp docs/speculative.md): DFlash + local convolution + a **candidate selector** that picks one coherent path through top-k candidates per position (FLM doc: "picks one coherent path through its top candidates"). `--spec-draft-p-min` truncates at low selector prob. llama.cpp PRs #27816, #30663. **DSpark** (arXiv 2607.05147) = DFlash + Markov head. **LiliCorr** = DFlash + candidate scorer.
- **MTP**: draft head(s) trained jointly with / on top of the target, reusing target hidden state (+ shared KV for Gemma assistants). Qwen3.8 has native MTP head used by FLM; Qwen3.5-4B checkpoint MTP head: not verified, FLM doesn't use it (FLM ships DFlash2 instead).
- **EAGLE-3 / Medusa**: llama.cpp supports EAGLE-3 (`COMMON_SPECULATIVE_TYPE_DRAFT_EAGLE3`, common/common.h:184; AngelSlim/Qwen3-4B_eagle3 exists - Qwen3, not 3.5). FLM: nothing. Medusa not in llama.cpp spec types at all.
- **PLD / ngram / suffix / lookahead**: draftless; see section 6.

### 3. FLM verify-pass costs (the key numbers)

Qwen3.5-4B DFlash2 [SRC dk/qwen3_5vl_npu/qwen3_5vl_speculate_impl.hpp:45-53, measured by AMD on "the 4B, 256-token replies at 2k..16k"]:

```
cycle(ctx_k) = 93 + 7.95*k  ms    (draft 5 layers + extend + 8-row verify + lm_head_8 + accept/commit)
step (ctx_k) = 49 + 1.26*k  ms    (plain one-token decode)  -> 20.4 tok/s at ctx 0 (matches docs 20.2 tok/s)
break-even tokens/cycle = cycle/step
```
Verify is a fixed **8 rows** (7 drafts + last token) - `SPEC_MAX_DRAFT = 7` (src/common/AutoModel/modeling_qwen3_5vl.cpp:891); a draft of 3 costs the same cycle as a draft of 7. Verify attention "streams the context once per two rows" so it grows ~6x faster with ctx than plain step (7.95 vs 1.26 ms per 1k). Part of each cycle runs on the CPU (delta-net state update of accepted tokens, drafter elementwise): qwen.md:541 - relevant on battery/low-power CPU [EST: this hurts spec more than plain].

Break-even and speedup table (my arithmetic from the formula; speedup = AL * step/cycle):

| ctx | cycle ms | step ms | break-even AL | speedup @AL=3 | @AL=4.3 | @AL=5.5 |
|---|---|---|---|---|---|---|
| 0.5k | 97 | 49.6 | 1.95 | 1.53x | 2.2x | 2.8x |
| 1k | 101 | 50.3 | 2.01 | 1.49x | 2.14x | 2.7x |
| 2k | 109 | 51.5 | 2.12 | 1.42x | 2.03x | 2.6x |
| 4k | 124.8 | 54.0 | 2.31 | 1.30x | 1.86x | 2.4x |
| 9k | 164.6 | 60.3 | 2.73 | 1.10x | 1.57x | 2.0x |
| 16k | 220 | 69.2 | 3.18 | 0.94x | 1.35x | 1.7x |

AMD's measured per-group speedups (v1.0.15, "Test System 2", base 20.2 tok/s; docs/docs/benchmarks/qwen3.5_results.md:143-160): math 2.53x, **tool calls 2.12x (42.8 vs 20.2 tok/s)**, reasoning 1.83x, code 1.63x, chat 1.19x, CJK 0.98x, creative 0.97x. Tool-call group = 8 prompts, short ctx. 2.12x at ~2k => AL ≈ 4.3 (my inversion). v1.0.17 verify is faster still (GSM8K 43.4 -> 48.4 tok/s, same file l.138).

Gemma E4B-MTP [SRC gemma4-mtp.md:42-50, Strix Point 12c]: tool call (`get_weather`) 31.5 vs 14.4 tok/s = **2.18x**, GSM8K 1.86x (AL 3.33), K=3 default (`FLM_MTP_K` 1..7), chat turn2 1.16x, past 1024 ctx 1.00x. Guard cost model for the DFlash Gemma engine: cycle 114+0.0024*ctx ms vs step 75+0.0022*ctx (`dk/gemma4e_dflash/gemma4e_dflash_spec.cpp:233-244`), break-even AL ~1.5 - much cheaper verify than Qwen (Gemma has 7 global layers + sliding window), which is why it holds up in ctx; but the 1024 window kills it for us.

### 4. Why DFlash2 lost at 9k ctx (8.0 s vs 7.2 s), ranked

1. **Break-even 2.73 tok/cycle at 9k** (table above) vs ~4.3 achievable on short prompts. AMD docs say the same: "about 2.1 tokens per step at 2k, 2.7 at 8k and 3.2 at 16k ... between 8k and 16k expect ~0.93x-1.2x" (qwen.md:538).
2. **Draft starved of context.** The draft reads only the last `TAP_WINDOW = 2048` positions of target taps (`dk/qwen3_5vl_npu/qwen3_5vl_speculate.hpp:114`; docs qwen.md:539). Our 7.4k-token tool block is mostly outside it. Worse, with Lemonade's FLM prefix cache the reused prefix is *not* fed to the draft: "After a saved prompt is reused it starts without the reused part and fills up again from the tokens that follow, so the first steps accept less" (qwen.md:539). Tool call JSON copies names/param keys from the schema => exactly the stuff the draft can't see => AL collapses to ~2.5. [EST backed out: 8.0 s observed = 70 tok/AL cycles * 255 ms (9k cycle, scaled x1.55 battery) -> AL ≈ 2.4; consistent.]
3. **Fallback logic wastes the first cycles.** After `fb_cycles=8` cycles if tokens < `fallback_min(ctx)` (=2.73 at 9k) * 8, the reply reverts to plain decode (`speculate_impl.hpp:692-697`). With 70-token replies, 8 cycles at 255 ms = 2 s spent probing ~20 tokens (plain would take 1.9 s) and then no benefit on the remainder. Tunables exist: `QWEN35_FALLBACK_CYCLES` (0 = never fall back), `QWEN35_FALLBACK_MIN` (l.172-173). Setting env in the lemonade service unit is possible (we can't pass flags, but env is inherited) [unverified that Lemonade forwards env to flm child - should be, test].
4. **Per-request fixed costs on short replies**: the first cycle "primes" the draft over the prompt (charged to prefill; `last_speculation_prime_us`), the generation preamble is prefilled as 4 tokens (modeling_qwen3_5vl.cpp:897-899), `malloc_trim` after every spec reply (l.28-40 `release_idle_heap`). All small vs 70-token decode but not zero [EST ~10s of ms - 100 ms].
5. **Grammar/`tool_choice` path**: every verify row is sampled through `_sample_row` with the constraint (l.858-888): CPU work over a 248k vocab x up to 8 rows per cycle. Cost not measured by AMD [could not verify; measure with the retest].
6. Battery low-power: CPU parts of the cycle (item in section 3) slow down more than the NPU-bound plain step [EST, unmeasured].

Also: docs warn greedy requests with default `presence_penalty 1.5` take the sampled-compare path; send `presence_penalty: 0` + temperature 0 to use the engine-side argmax fast path (qwen.md:535; request_parameters.md:47,110). With `tool_choice`/`response_format` grammar active it always takes the chooser path - speculation keeps working (request_parameters.md:47).

### 5. Expected tok/s at <=2k ctx (battery) [EST]

Calibration: user plain decode 13.2 tok/s = 75.8 ms/step vs AMD 49 ms/step at ctx 0 => scale s = 1.55 (assume all phases scale; likely cycle scales a bit worse because CPU parts, so treat result as optimistic by ~10%).

At ctx 2k: plain step = 51.5*1.55 = 80 ms (12.5 tok/s); cycle = 109*1.55 = 169 ms.
Call 1 ≈ 70 tokens (69 after the prefill-sampled first):

| AL (tok/cycle) | cycles | time | tok/s | vs plain 5.5 s |
|---|---|---|---|---|
| 2.5 (bad: cold draft) | 28 | 4.7 s | 14.8 | 1.17x |
| 3.0 | 23 | 3.9 s | 17.7 | 1.42x |
| 4.3 (AMD tool-call group) | 16 | 2.7 s | 25.5 | 2.0x |
| 5.0 | 14 | 2.3 s | 30 | 2.4x |

Plan on AL 3.0-4.3 => **18-26 tok/s, call-1 decode 2.7-3.9 s instead of 5.5 s; saving 1.6-2.8 s/request** (~25-45% of Qwen's 6.4 s). Call 2 (the prose reply, ~30-40 tok, chat group 1.19x) gains little; eliminating call 2 via the `say` field is the bigger lever (other agent's topic) and then the whole request is spec-friendly tool JSON.

At 9k same AL 4.3 would give 1.57x, but real AL at 9k was ~2.4 => 0.9x. So **context diet is the unlock**: route to a handful of tools (~1-1.5k tokens total) and keep the stable system+core prefix short.

Tension: the prefix cache saves prefill (7.4k tok at ~1000 tok/s battery = 7 s!) but cold-starts the draft. At <=2k total, a cold prefill is only ~1.5-2 s at 920-1340 tok/s battery prefill (user numbers; AMD v1.0.17 claims 2268-2400 tok/s), so test BOTH: prefix cache ON vs `--prefix-slots 0`/`FLM_DISABLE_PREFIX_SLOTS=1` (prefix_cache.md:59,64) - with cache off the draft is primed on the whole (<=2048) prompt "charged to prefill" and AL should be higher. Cache hit with a ~1k shared system+tools prefix would leave the draft blind to the tool schemas - exactly the bad case. Decide by measurement.

### 6. Draftless / training-free options and what they'd give on Panda's JSON

Workload: Qwen-format tool call (`<tool_call><function=NAME><parameter=K>V</parameter></function></tool_call>` template tokens, ~60-80 tok). Fraction of tokens that are (a) template scaffold - deterministic, (b) names/keys - from schema, (c) values - copied from user text or novel. [EST: for typical Panda calls ~45-60% scaffold+names, ~25-35% copied values, ~10-20% novel/EOS.]

- **PLD / prompt-lookup / ngram-simple/map-k** (llama.cpp `common/ngram-map.cpp` `common_ngram_simple_draft` l.40ff; docs/speculative.md:196-218): match last n tokens in prompt+history, propose following m. Since the 7.4k schema is IN the prompt, after `<parameter=` ... it can find `path` etc.; value copying from user message works too. Zero draft cost, drafts arbitrary length (we only use 7). Weakness: first token of each field is ambiguous (n-gram match hits many places), and short 70-token replies give little history for self-matching. [EST AL ≈ 2-3 on this workload; tool-call-from-prompt copy is its best case.] Cost per cycle = same 8-row verify (93+7.95k ms) so needs AL > 2.1 at 2k to win - **marginal alone**.
- **ngram-mod** (common/ngram-mod.cpp, speculative.cpp:2614; rolling LCG hash -> next token, shared across server slots, ~16 MB): *learns across requests* - that is the useful property for Panda: the scaffold `</parameter>\n</function>\n</tool_call>` and frequent tool names become hits after a few requests. Variable draft length. Can be pre-warmed offline from our 386-scenario eval outputs (llama.cpp ngram-cache supports loading external statistics from file: docs/speculative.md:~190 "External statistics can also be loaded"; `common/ngram-cache.cpp`, 3-level cache). This is "SuffixDecoding"-like (SuffixDecoding arXiv 2411.04975: suffix tree over past outputs + prompt, per-request adaptive length) [WEB-memory, not re-verified].
- **ToolSpec (arXiv 2604.13519, Xia et al., training-free)** [WEB snippet]: FSM alternates between deterministic schema token filling and speculative generation for variable fields, plus retrieval of earlier calls; up to 4.2x. **OoO-Spec (2608.00814)** [WEB]: small Qwen3-0.6B sidecar predicts function + argument values in parallel/out-of-order while main model decodes; 2.46x-5.34x vs AR (mean 3.89x vs ToolSpec 2.95x) under greedy batch-1, 7 targets incl. Qwen3-4B (+34.1% over ToolSpec); sidecar trained once, not target-specific. **SchemaFill (2610.07086)** [WEB]: slot-parallel, up to 4.05x vs AR on Glaive/BFCL; vs EAGLE-3 base 1.64x. Caveat for us: all measured on GPUs where a verify of k extra tokens is ~free; on our NPU the 8-row verify is 1.9x-2.1x a plain step so realized gain = AL/2.1 not AL. A "4x" paper number means AL≈4 at best => ~1.9x. Same ceiling as DFlash2 on tool calls, and they stack only if drafts come from the schema FSM *and* DFlash2 fills the unknown slots.
- **Grammar-forced jump-forward** (xgrammar `GrammarMatcher.find_jump_forward_tokens()`, /tmp/claude-0/src/xgrammar/python/xgrammar/matcher.py:435): tokens the tool-call grammar forces uniquely can be appended as 100%-accept drafts. FLM's `src/common/chat/chat_constraint.cpp` has a grammar engine but no jump-forward (grep: none). This is the cheapest ToolSpec-style draft: the grammar already exists in FLM; forced tokens = scaffold + (with `tool_choice` forced to a named function) the function name and all parameter keys. [EST: forced fraction 40-55% of tokens => in 8-row cycles: AL ≈ 1 + forced_run_lengths; mixing with DFlash2 for the free positions gives AL > 4.5.] Needs engine hook (below).
- **Lookahead decoding (Jacobi n-gram)**: needs extra parallel rows per step; FLM verify fixed at 8 rows, no support; gains modest at batch 1 (~1.3-1.8x GPU); skip.
- **Self-speculation / layer-skip, Medusa heads**: need training and engine kernels; no FLM engine support; skip.
- **EAGLE-3** (1-layer AR drafter; llama.cpp supports, `AngelSlim/Qwen3-4B_eagle3` is for Qwen3 not 3.5): on NPU needs k sequential draft passes; DFlash is strictly better here (one pass drafts 7). skip.

### 7. Where to hook an external/schema drafter in FLM (porting design, with llama.cpp as reference)

FLM structure [SRC]:
- Wrapper (compiled into `flm` binary; `src/common/AutoModel/modeling_qwen3_5vl.cpp`): `_speculative_generate` (l.842) loops `engine->speculate(last_sampled_token, max_draft<=7)`; verifies with its own sampler/grammar chooser (l.858-888) = proper speculative sampling.
- Engine (`dk/qwen3_5vl_npu/`, OPEN source in flm-dev-kit, built to `libqwen3_5vl_npu.so`, prebuilt copies in `src/lib/hrx/`; XRT path is for Linux): `qwen3_5vl_speculate_impl.hpp` `speculate_cycle`; draft happens at l.483 `s.df->draft(pos, last_token, anchor_emb, mask_emb, no_lm, blk+1)`; verify = `verify/{attn_sequence,gdn_sequence,lm8}.cpp` using prebuilt `verify.xclbin` + `lm_head_8.xclbin` (`src/xclbins/Qwen3.5-4B-NPU2/`). NPU kernels (xclbins, `src/lib/hrx/*.so`) are binary-only; host code of engines is open (build: `flm-dev-kit/FLM_DLL/build_qwen3_5vl.sh`).
- Hook point: replace/augment `s.df->draft` output (the 7 candidate ids; engine only needs ids, then verify takes `[last, d1..d7]`; shorter drafts are legal - pad / decline). A new hook `set_external_drafts(std::vector<int>)` set by the wrapper before `speculate()` (wrapper has tokenizer, grammar matcher, prompt tokens) is the clean design: wrapper computes drafts = (jump-forward tokens | PLD match | ngram-mod) and passes them; engine: if external draft non-empty use it, else DFlash2. Note `causal_lm` vtable must stay unchanged (comment in `gemma4e_dflash.hpp:"Everything below is NON-virtual on purpose"`) => add non-virtual method + `dynamic_cast` like the Gemma wrapper does.
- Note the engine's draft context must still be kept in sync (taps of committed rows added to draft ctx) if you want to fall back to DFlash2 in the same reply; with external-only drafting skip `df`.
- Also relevant: engine says verify rows take drafts "chosen = sample == draft" (D11) so any draft source stays lossless.

llama.cpp reference designs (all in `common/speculative.cpp`, 3817 lines; `common/ngram-*.cpp`; docs/speculative.md):
- `common_speculative_impl` interface per type (l.180) with per-seq state; impls listed: draft_simple (221), eagle3 (517), dflash (985), dspark (1419), dflash2 (1688), lilicorr (1851), **mtp (1982)**, ngram_simple (2515), ngram_map_k (2560), ngram_mod (2614), ngram_cache (2789); multiple types can be chained comma-separated (`--spec-type ngram-mod,draft-dflash2`; "draftless has higher precedence") - this chaining is the design to copy: try cheap ngram/grammar draft first, fall back to the neural draft.
- Adaptive knobs to port: `--spec-draft-p-min` (truncate at low confidence - saves nothing on NPU since verify is fixed 8 rows, but avoids wasting accepted-length statistics), `--spec-ngram-map-k-min-hits`, `--spec-synth-len L` (benchmark verify with synthetic acceptance - **very useful for our retest: measures pure cost at a chosen AL**, docs/speculative.md "Synthetic Acceptance"), probabilistic draft sampling.
- llama.cpp itself can run DFlash2 drafts for Qwen3.5? (`--spec-type draft-dflash2`; Qwen3.5-4B z-lab drafts exist [WEB huggingface z-lab/Qwen3.5-4B-DFlash]; DFlash2 variant `vllm/Qwen3.5-4B-DFlash2` per FLM doc link). Useful as an off-NPU AL oracle: run Panda's eval prompts through llama.cpp CPU with `--spec-draft-n-max 7` and read acceptance stats to get AL per scenario without touching the NPU. [EST: slow on CPU but fine for 386 scenarios offline].

### 8. Training a cheaper/better drafter (Kaggle T4/P100, LoRA)

What would be trained: a **DFlash2 draft fine-tuned (or from-scratch) on Panda-style tool-call traffic for Qwen3.5-4B** so AL on our JSON rises from ~4 to maybe 5.5-6.5. Starting point: `vllm/Qwen3.5-4B-DFlash2` (Apache-2.0, FLM doc qwen.md:500) - continue-train on target-generated tool calls. Converter to FLM exists and is generic: `flm-dev-kit/FLM_Q4NX_Converter/convert_dflash2.py <hf_dir> <out_dir>` (-> `dflash_weight.q4nx` + config.json; header says Qwen3.8 class `Qwen38DFlash2` but model_list uses same file names for Qwen3.5 `dflash_weight.q4nx` + `draft_vocab.txt`; whether the Qwen3.5 variant needs another converter class/`draft_vocab.txt` generator is NOT verified: check `q4nx/models/` and `check_dflash2_q4nx.py`). Package dir layout from model_list.json:1286-1291: config.json, dflash_weight.q4nx, draft_vocab.txt; FLM looks for it via `draft_model_path`.
- Recipe references: NVIDIA NeMo AutoModel DFlash recipe ([WEB] docs.nvidia.com/nemo/automodel/recipes-e2e-examples/dflash-speculative-decoding: target-regenerated responses, draft shares/freezes target embed+lm_head, trains stack+fc+norms; logs accept_len); vllm-project/speculators DFlash2 PR (mgoin/Qwen3-4B-speculator.dflash2, 3 epochs, regenerated Qwen3-8B trajectories); z-lab says training code "soon" [WEB]. 
- Data: our 386-scenario eval + synthetic expansion; generate with Qwen3.5-4B itself (self-distillation, temp 0.2, thinking off, the real 78 schemas / routed subsets, PL+EN) -> 20-50k tool-call samples (~70 tok out, ~1.5-2k in). [EST token budget: 30k x 2k = 60M prompt tokens; but only the ~70 response tokens/sample need drafter loss (~2M response tokens) - drafter ctx features only needed over the window].
- Compute [EST]: target forward to extract 5 layer taps: 4B fp16 = 8 GB fits T4 16 GB (T4 has no bf16; fp16 risk for Qwen3.5 delta-net, use P100? also no bf16. 2xT4 on Kaggle). Target fwd 8 GFLOP/token*... 60M tok x 8 GFLOP = 4.8e17 FLOP ≈ T4 at ~25 TFLOPs effective = 5.3 h per 60M tokens on one T4; truncating prompts to 1k and caching taps only for last 512 ctx + response cuts 4-5x -> ~1-2 h. Storage of taps: 5 x 2560 x 2 B = 25.6 KB/token; 2M response + 0.5k ctx x 30k = 15M tok => 380 GB - too big: train online (target frozen in 4-bit/8-bit, hidden states computed on the fly) or limit to ~400k positions (10 GB). Draft training itself: ~0.5B params, tiny. Realistic: **12-30 GPU-hours on 2xT4 (Kaggle 30 h/week quota)**, 1-2 weeks of quota incl. data generation (generation of 30k x 70 tok with 4B on T4 via vLLM/HF ≈ 2-4 h). Risk: moderate; AL gain uncertain (+0.5-1.5) [EST]. LoRA on the draft is possible (r=32) but the draft is only 0.5B - full fine-tune fits.
- Gemma E2B: training a MTP assistant for the LoRA'd E2B = distill Google's 4-layer assistant on LoRA-merged E2B outputs (~80M params; trivially trainable on T4, <8 GPU-h) BUT useless until FLM engine supports E2B MTP. Do not start.
- Do NOT train Medusa/EAGLE heads: no runtime.
- Cheaper training-free alternative first: ngram-mod/PLD + grammar jump-forward drafts (section 6), 0 GPU-hours.

### 9. Concrete retest plan (<=2k ctx), all on the laptop, battery profile, FLM 1.0.17

Fixed: Lemonade can't pass flags, so test with `flm serve` directly first (same binary), then via Lemonade with env.
Prompts: 40 scenarios from core/eval/ (mix PL/EN), each with routed tool subset so total prompt = 0.6k / 1k / 2k / 4k / 9k tokens (pad with real schemas); thinking off, temperature 0, `presence_penalty: 0`, `top_k 1`, `tool_choice:auto` and again with forced `tool_choice` (grammar path).

```
## A/B on the same server/model, no restart:
FLM_DISABLE_SPECULATION=1 flm serve qwen3.5-dflash2:4b --ctx-len 16384 --pmode ... (ignored on Linux)
flm serve qwen3.5-dflash2:4b --ctx-len 16384                         # spec on
## variants:
FLM_DISABLE_PREFIX_SLOTS=1 | --prefix-slots 0        # cold prefill, draft primed with whole prompt
QWEN35_FALLBACK_CYCLES=0                              # never give up speculating
QWEN35_FALLBACK_MIN=1.5                               # lower bar
FLM_HEAP_TRIM_LOG=1                                   # malloc_trim cost
```
Read: server log line printed per reply by `header_print("FLM", engine->speculation_stats())` (modeling_qwen3_5vl.cpp:665): mean accepted length, draft hit rate, cycles, fallback replies; and `speculation_timing()` phase table (Prime / Extend / Draft / Verify(layers, lm_head) / Commit, speculate_impl.hpp:727-752) - gives verify ms at each ctx on OUR hardware, to replace the AMD cost model. `usage.flm_prefix_cache.lookup/matched_tokens` per response.
Metrics: decode tok/s (usage timing), TTFT, AL, per-phase ms, calls with fallback. Decision rule: adopt dflash2 if decode speedup >=1.4x at the ctx Panda will actually send AND TTFT regression <0.3 s.
Expected [EST]: at 0.6-1k: 1.8-2.2x (23-28 tok/s); 2k: 1.6-2.0x (20-25); 4k: 1.3-1.6x; 9k: 0.9-1.2x with defaults, ~1.1-1.3x with FALLBACK_CYCLES=0 only if AL>=3.
Also measure `FLM_DISABLE_SPECULATION=1` on the dflash2 tag vs `qwen3.5:4b` plain to confirm no baseline penalty (qwen.md:540: bit-identical).
Accuracy: run full 386 eval spec-on vs spec-off; docs claim output differs only at bf16 near-ties (mean top-100 KL 0.0016, qwen.md:536) but the first token is computed via a 4-token prefilled preamble (KL 0.013 vs plain) - verify 349-equivalent scoring (Qwen 341/386) unchanged. Risk low.
Side-test (zero NPU): llama.cpp `--spec-type draft-dflash2 --spec-synth-len L` and real draft on CPU to get AL per scenario, + `ngram-mod` AL on the same prompts to see if draftless can reach AL>3.

### 10. Ranked levers (this topic)

| # | Lever | Expected speedup on this laptop (math) | Accuracy risk | Effort | Works today? |
|---|---|---|---|---|---|
| 1 | Qwen3.5-4B-DFlash2 with **context <=2k** (tool routing to ~8-12 schemas, short sys prompt), spec on, `presence_penalty 0` | call-1 decode 5.5 s -> 2.7-3.9 s (1.4-2.0x) [EST §5] ; Δ ≈ -1.6..-2.8 s/request | ~none (lossless verify; KL 0.0016) | low (prompt/tool routing work in Panda; swap model tag) | **yes** (installed) |
| 2 | Tune fallback env: `QWEN35_FALLBACK_CYCLES=0`/`MIN` and test prefix-cache off | recovers the ~2 s probe waste at 9k; maybe 0.9x -> 1.1-1.2x at 9k, +0.1-0.3x at 2k [EST] | none | very low (env var in service unit) | yes (needs env pass-through, test) |
| 3 | Eliminate call 2 (say-field) so every request is spec-friendly tool JSON | enables lever 1 on 100% of tokens (reply prose only gets 1.2x) | low | other topic | yes |
| 4 | Grammar jump-forward / schema FSM drafts (ToolSpec-lite) injected as external drafts, + DFlash2 for free slots | AL 4.3 -> maybe 5-6: 2.0x -> 2.4-2.9x at 2k [EST]; 9k: ~1.9x | none (verified) | high: C++ in modeling_qwen3_5vl.cpp + engine hook + rebuild flm & `libqwen3_5vl_npu.so`; unknown whether Lemonade-bundled flm can be swapped | no |
| 5 | ngram-mod/PLD prewarmed from eval outputs as first-chance draft | AL gain uncertain (+0..1) [EST]; free GPU-hours | none | high (same hook as #4) | no |
| 6 | Fine-tune DFlash2 draft on Panda tool-call data (self-distilled) | AL +0.5..1.5 => +12-35% on top of #1 [EST] | none | medium-high: 12-30 T4-h, data gen, convert (convert_dflash2.py), package; converter variant for Qwen3.5 unverified | no |
| 7 | Gemma4-E4B-MTP (E4B, not E2B) | tool call 2.18x on Strix Point [SRC], but 1024-token drafting window + our LoRA is E2B + footprint 8.9 GB on 16 GB RAM | LoRA re-train on E4B | very high | no for our prompts |
| 8 | Gemma E2B MTP | would be ~2x if AMD ships it; engine hardcodes E4B | - | needs upstream | no |
| 9 | EAGLE-3 / Medusa / lookahead / layer-skip | no runtime in FLM | - | huge | no |

### 11. Could not verify
- arXiv PDFs and ai.google.dev blocked (DNS not allowed): ToolSpec/OoO-Spec/SchemaFill/Gemma MTP page numbers are from search snippets only.
- Whether Lemonade forwards env vars (QWEN35_*, FLM_*) to the flm child, and whether it ships/pins its own flm binary (affects #4-#6).
- Whether Qwen3.5 DFlash2 conversion uses `convert_dflash2.py` unchanged (class name is Qwen38DFlash2) and how `draft_vocab.txt` is generated.
- E2B `verify.xclbin`/`lm_head_8.xclbin` existence under `src/xclbins/Gemma4-E2B-IT-NPU2/`.
- Battery-profile scaling of the cycle/step cost (assumed uniform x1.55).
- AMD benchmark machine for the "Test System 2" cost fit not identified (qwen3.5_results.md:23-25 lists Kraken Point 32 GB for System 1; System 2 line not read).


---

## C. Agent protocol: fewer decoded tokens, fewer calls, more cache hits

Scope: Panda repo at `/home/user/panda-assistant` (HEAD 53a29fe, 0.36.0), FastFlowLM (FLM) at `/tmp/claude-0/src/FastFlowLM` (HEAD cd13ae3), Lemonade at `/tmp/claude-0/src/lemonade` (HEAD bc44405).
Nothing in the repo was edited. A scratch tokenizer and a latency model live in the session scratchpad. Their results are quoted below and labelled MY ESTIMATE where they are not measurements.

### 0. TL;DR (ranked, Qwen3.5-4B first, Gemma in brackets)

| # | Lever | Qwen avg/request | Gemma avg/request | Accuracy risk | Effort | Works today? |
|---|---|---|---|---|---|---|
| 1 | Template more final answers (Polish confirmations, "action" tools, "info" tools) so call 2 is skipped | -1.26 s (6.18 -> 4.92) | -0.63 s (3.18 -> 2.55) | low (no LLM text) | low-med | yes |
| 2 | Stream the `reply` tool's `text` argument to the UI while it decodes (today it appears only after EOS) | 0 total; first word arrives ~3.5 s sooner on chat replies | 0 total; ~1.7 s sooner | none | low | yes (FLM streams partial args) |
| 3 | Prefill the deterministic call skeleton with `continue_final_message` | -0.3 s (header only) up to -1.4 s (name predicted, 1-param tool) | -0.15 to -0.7 s | medium (loses grammar/`tool_choice:required`) | med | probably (needs a probe) |
| 4 | Compact positional call format | -1.0 s | -0.5 s | high for Qwen; acceptable only for the Gemma LoRA you train | high | not through FLM's tool API |
| 5 | Re-warm the prefix after anything that changes it; log `flm_prefix_cache.miss_reason` | avoids a 7-9 s cold miss | avoids ~2.5-3 s | none | low | yes |
| 6 | Keep the NPU out of runtime-suspend (5 s autosuspend) | unmeasured, MY ESTIMATE 0.1-0.5 s on the first request after idle | same | none | low (sysfs/udev) | yes, needs a measurement |
| 7 | Execute a tool as soon as its args close, and show the chip when the name arrives | -0.2 s plus a chip ~0.25 s sooner | -0.1 s | none | low-med | yes |
| 8 | "Say" field plus forced `tool_choice` | not recommended: templated replies beat it (see 3.3) | | | | |

Combined 1+3+4 on the model below: Qwen 6.18 -> 3.58 s, Gemma 3.18 -> 1.88 s. Excluding the compact format (4): Qwen 4.58 s, Gemma 2.39 s.

The model reproduces the measured eval (Qwen 6.4 s) well. It under-predicts Gemma (model 3.2 s, measured 4.0 s), so treat the Gemma absolute numbers as optimistic and use the deltas.

### 1. What the repo actually does today (verified by reading)

#### 1.1 Prompt and tool layout

- Request body is built in `FlmClient::chat_stream_once` (`core/src/flm.rs:1170-1230`). Fields: `model, messages, stream:true, stream_options.include_usage, tools, temperature, max_tokens, tool_choice, think`.
  - `think:false` is sent whenever tools are sent (`Agent::stream`, `core/src/agent.rs:1699-1720`).
  - Temperature is 0.2 (`TOOL_TEMPERATURE`, agent.rs:19).
- System message is built by `Agent::system_message` (agent.rs:614-672) in this order:
  1. `SYSTEM_PROMPT` (agent.rs:142-203)
  2. the web, memory, skill, screen, vision and escalate fragments
  3. a "tail": machine description, `self_info`, notes (memory and skills), chat summary, and `examples_text()`
- Tools are NOT in the system string. They are sent as `tools` and rendered by FLM's Qwen3.5 template **before** the system text.
  - `src/test/message_roles/templates/qwen3_5.jinja:46-60`: `<|im_start|>system\n# Tools ... <tools>{one tojson per tool}</tools> ... format instructions`, then `\n\n` + the system content.
  - So the prompt order is `[tool JSON x78][format boilerplate][Panda system prompt][machine/notes/examples]`.
- Routing is OFF at 16K ctx. `service.rs:402`: `agent.route_tools = ctx < flm::ALL_TOOLS_CTX_LEN (16384)`. With Lemonade's ctx 16384 all 78 tools go on every request, in fixed order.
  - Comment at `flm.rs:140-145` records the eval 91.3% (all tools) vs 91.1% (routed), and 0.65 s vs 4.3 s to first token.
  - Routing code (`groups.rs`, `Agent::routed`, `activate`, `more_tools`) is only exercised below 16K or for the capped hand-off model (agent.rs:897-905).
- `context.rs::system_context` already keeps the machine block volatile-free (no free RAM, no battery %). Only "Today: <date>" changes, once a day. It does call `connect::known_names()` with a 3 s timeout, which can return an empty list; see 5.3.
- Round 0 forces a call: `reply_round = offer_reply && round == 0` (agent.rs:1066) gives `tool_choice:"required"`, and `reply(text)` is a tool offered in every round so the tool array is identical across rounds (agent.rs:1060-1071, `final_reply_schema` at 2009).
- Call 2 (after tool results) is `tool_choice` auto, plain text content.

#### 1.2 Calls per request and what already skips call 2

- `quick_confirm` (agent.rs:1337-1360): after one English, single-action request whose tool is in `tools::CONFIRMS` (`core/src/tools/mod.rs:185-216`, 30 tools), the tool's own one-line result (<=140 chars, no newline, not "Error") is shown as the answer and the turn ends. Polish is excluded because the strings are English.
- `FINAL_ANSWER` results (research) are shown as written (agent.rs:1361-1380).
- `FINAL_ERROR` results end the turn with a canned sentence (agent.rs:1381-1405).
- Everything else costs a second model call.

#### 1.3 Streaming

- `Agent::stream` (agent.rs:1699) forwards `StreamEvent::Text` to `cb.text()` live.
- Tool calls and the `reply` tool arrive only in `StreamEvent::Done`. `SseParser` accumulates `tool_calls` deltas into `self.calls` and only emits them from `finish()` (`flm.rs:598-633`).
- **Consequence:** a chat answer (round 0 is forced to the `reply` tool) is displayed only after the whole call has decoded (`cb.text(&text)` at agent.rs:1087-1097).
- `cb.tool_started` fires in `run_call` (agent.rs:1954), after Done. The tool chip also waits for EOS.

#### 1.4 Warm-up

- `service.rs:644-668 preload()` calls `make_agent().warm()` only when the model has just been loaded. The window calls `preload()` only while the state is not "Loaded" (`app/src/window.rs:1233-1241`).
- `Agent::warm` (agent.rs:813-837) sends the exact round-0 request (tools, reply tool, `tool_choice` required) with user "." and `max_tokens:1`.
- There is no re-warm afterwards: not after a memory/skill edit, not after FLM restarts or a hand-off model swap, not after NPU idle.

#### 1.5 Eval evidence for tool-use mix (`core/eval/scenarios.json`)

180 scenarios + 206 paraphrases = 386 prompts. Counting the scenarios' expected tool lists (script in scratchpad):

| class | prompts | share |
|---|---|---|
| single tool already in `CONFIRMS` (templated today, English only) | 155 | 40% |
| single "action" tool not in `CONFIRMS` (create_event 11, send_text 6, send_file ~11, draft_email 8, open_terminal 5, save_screenshot 4, rewrite_selection 9, write_file/edit_file 4, images_to_pdf, run_app_action, use_skill/save_skill, open_file, show_in_files ...) | 55 | 14% |
| single "info" tool whose result could be printed (get_events 15, get_system_info 7, get_weather 6, get_status 5, list_servers 4, list_networks/bluetooth/devices/reminders, clipboard_history 4, find_settings/get_setting 4, find_contact 6 ...) | 57 | 15% |
| single tool whose answer needs the LLM (web_search 6, ask_document/read_file 9, research 5, search_mail/everything 12, read_web_page, look_at_screen, search_apps, ask_smarter_model ...) | 45 | 12% |
| no tool (chat) 45 + multi-step 29 | 74 | 19% |

Polish prompts are about 36 of 386 (9%). This is a caveat: real usage is Polish+English and likely has a bigger Polish share, which makes the Polish-template lever worth more than shown.

The eval is skewed toward things that are testable, not toward real frequency. Re-weight with `rounds.jsonl` (README:57), which logs the `calls` per round.

### 2. FLM / Lemonade facts that constrain the design

#### 2.1 FLM prefix cache (`src/common/prefix_slot_cache.cpp`, `src/include/prefix_slot_cache.hpp`)

- It is a token-level snapshot cache: each slot is a saved engine state plus the token list it was saved after. `resume()` picks the longest slot whose token list is a **complete prefix** of the new prompt (`prefix_slot_cache.cpp:216 has_prefix(full_tokens, slot.tokens)`). A slot that differs by one token is useless.
- Defaults: 8 slots, 4096 MiB (`:17-18`), `kDefaultMinBoundary=512` and `kDefaultMinEndGain=128` (`prefix_slot_cache.hpp:93,103`).
- Two kinds of slot:
  - **Boundary slot**: end of the whole system message (everything before the first user turn), saved when >=512 tokens. This is the "instructions + all tools" snapshot the `warm()` call creates.
  - **End slots**: after each request, only if >=128 tokens past an existing covering slot. They are evicted before boundary slots.
- The request's `usage` carries `prompt_tokens_details.cached_tokens` and `usage.flm_prefix_cache` (hit, miss_reason, matched_tokens, slot id, hint; `src/server/prefix_cache_usage.hpp`, `protocol_openai_chat.hpp:195-207`). Panda reads only the first one (`Usage` in `flm.rs:528`).
- A model swap drops all slots (`PrefixSlotCache::attach` -> `forget_all`). A hand-off to the smarter model therefore costs a cold prefill on return.

Implications:
- Because tools come first in the Qwen template, any change to the tool list, the system prompt, the machine block, memory, skills, the summary, or the examples changes the whole system message. There is no intermediate "end of tools" slot, so the boundary slot misses and the full prompt (~9k tokens, 6.7-9.8 s on Qwen at 920-1340 tok/s) is re-prefilled.
- "Route groups appended after a static prefix" cannot work with this cache. A joined group changes the middle of the prompt, and each tool-set variant needs its own boundary slot. With 12 groups the variants explode and each costs a cold prefill of 2-9 s. All-tools-always (what Panda ships) is the right layout. Do not reintroduce routing at 16K.
- The user turn after the boundary is cheap. The measured 0.65 s first-token time at a cache hit is mostly fixed overhead plus snapshot restore, not the ~25-40 new tokens (those cost ~30-40 ms at 1000 tok/s). So speculative prefill of the typed text is worthless (<=40 ms, and a prefill shorter than 128 tokens would not be saved as a slot anyway). The only prefill worth pre-doing is the static prefix, and that is already done at load.

#### 2.2 FLM streaming and tool calls

- Tool-call deltas are streamed incrementally. `chat_compute_deltas` (`src/common/chat/chat_msg.cpp:20-54`) emits the first delta with id and name plus whatever arguments exist, then argument suffixes. The Qwen XML parser streams partial parameter values (`chat_parser.cpp:493`, `cut_partial_marker` only trims an unfinished closing tag).
  - So Panda could see `name` after ~8 tokens and the first characters of `text` after ~12.
- `tool_choice:"required"` or `{"type":"function",...}` is implemented as an xgrammar mask (`chat_grammar.cpp`). I found no jump-forward decoding: forced tokens still cost one forward pass each (only a mask is applied: `decode_constraint.hpp`). So the fixed XML scaffolding is paid for in decode time.
- `continue_final_message` is supported (vLLM extension, `rest_handler.cpp:565-600`). It continues the last assistant message's text. It is rejected when combined with `tool_choice` required/function or when that message has `tool_calls`. `chat_format_prefill` (`chat_format.cpp:322-343`) explicitly supports a continued message that "stops in the middle of a call" for tool-call formats. This is the hook for 3.2.
- No `stop` request parameter appears to be read (I did not find `"stop"` among the handled keys). Cancellation exists (`CancellationToken`, `rest_handler.cpp:1423,1438`), driven by the client connection. I could not verify that closing the socket aborts generation, so treat early-abort as unverified.
- FLM serves requests FIFO per device (`accelerator_queue.hpp`, capacity 10). A warm/ping in flight delays a real request by up to its duration. It is not preempted.

#### 2.3 What Lemonade does to a chat request (`src/cpp/server/backends/fastflowlm/fastflowlm_server.cpp`)

- Non-stream path: `FastFlowLMServer::chat_completion` (`:222-234`) copies the JSON and replaces `model` with the FLM checkpoint, then `forward_request`.
- Stream path (`:419-470`): same replace, and it injects `stream_options.include_usage=true` only when its usage log is enabled and the client did not ask (Panda does ask). `UsageChunkFilter` removes only the injected chunk.
- Bytes are proxied by `StreamingProxy::forward_sse_stream` (`streaming_proxy.cpp:173-`), with a 1 s heartbeat (`:`-comment lines) that Panda's `SseParser.feed` ignores because it only reads `data:` lines.
- `chat_context.cpp` adds `verbose`/`response_fields` only for llama.cpp recipes, not for FLM.
- Verdict: it preserves the prefix cache (the prompt is untouched; FLM renders it). It preserves streaming, `tool_choice`, `think`, `continue_final_message`, `chat_template_kwargs` and `usage.flm_prefix_cache`, because the body is forwarded as JSON. Overhead is one localhost hop (~1 ms, MY ESTIMATE). There is no `cache_prompt` or `id_slot` for FLM; those are llama-server concepts, and FLM's cache is automatic and token-keyed.
- Correction to the brief: Lemonade does accept an `flm_args` option, but only an allow-list (`flm_arg_resolver.cpp:122-141`): `--pmode --prefill-chunk-len --img-pre-resize --socket --q-len --preemption`. `--prefix-slots` and `--prefix-cache-mb` are NOT in it, so the 8-slot/4 GiB defaults stay, which is fine for one chat model. Panda's own `serve_command` could pass them (flm.rs:216-240) when it runs `flm serve` itself.
- Lemonade can host only one FLM chat server per NPU. Helper/smarter-model calls (`one_shot`, `ask_smarter_model`, research writers) swap models and drop FLM's slots, so the next main-model request is cold (~9k-token prefill).

#### 2.4 NPU runtime power

`drivers/accel/amdxdna/amdxdna_pm.c:13` sets `AMDXDNA_AUTOSUSPEND_DELAY 5000` ms. After 5 s with no work the device runtime-suspends. `aie2_hw_resume` -> `aie2_hw_start` (`aie2_pci.c:353,519`) re-brings up firmware and mailbox. Idle gaps between user turns are always >5 s, so every first request after idle pays the resume. The cost is not measured anywhere in the repo or driver (MY ESTIMATE 0.1-0.5 s; measure it, see 3.7).

### 3. Levers in detail

#### 3.0 Latency model (MY ESTIMATE, parameters stated)

Parameters:
- Qwen: decode 13.2 tok/s (75.8 ms/tok), TTFT with a cache hit 0.55 s fixed + new_tokens/1000 (README measures 0.65 s with a ~25-token turn), prefill 1000 tok/s.
- Gemma E2B: decode 26.4 tok/s ("~2x"), TTFT floor 0.30 s, prefill 3000 tok/s (README says Gemma reads prompts ~3.5x faster, `README.md` "Models" section).
- Tool execution 0.25 s average.
- Tokens per call and reply from the tokenizer experiment in 3.4 below.

Request classes use the eval shares from 1.5:

| class | share | call-1 tok | call-2 reply tok | new prompt tok for call 2 |
|---|---|---|---|---|
| A confirm (templated today if English) | 40% | 24 | (25 if Polish) | 60 |
| B action tools | 14% | 45 | 25 | 70 |
| C info tools | 15% | 22 | 40 | 350 |
| D needs LLM | 12% | 30 | 60 | 1500 |
| E chat (reply tool) | 12% | 18 wrapper + 40 text, 1 call | | |
| F multi-step | 7.5% | 70 | 40 (2 extra calls) | 400 |

A is split 70% English / 30% Polish. This is the assumed Polish share and is a guess.

Per-class latency (Qwen / Gemma, seconds):

| class | before | after template + skeleton |
|---|---|---|
| A (EN) | 2.64 / 1.47 | same |
| A (PL) | 5.19 / 2.75 | 2.64 / 1.47 (with Polish templates) |
| B | 6.79 / 3.55 | ~3.2 / ~1.7 |
| C | 6.46 / 3.34 | ~3.0 / ~1.5 |
| D | 9.73 / 4.78 | unchanged |
| E | 4.97 / 2.51 | unchanged (but first word visible sooner, see 3.5) |
| F | 15.1 / 7.6 | unchanged |

Cumulative averages (script `model.py` in the scratchpad):

| step | Qwen | Gemma |
|---|---|---|
| baseline | 6.18 | 3.18 |
| + Polish confirmations | 5.87 | 3.02 |
| + template B (action tools) | 5.51 | 2.85 |
| + template C (info tools) | 4.92 | 2.55 |
| + skeleton prefill (~5 tokens) | 4.58 | 2.39 |
| + compact positional format (-15 tokens/call) | 3.58 | 1.88 |

#### 3.1 Templated replies: skip call 2 for most tools (lever 1)

Today only 30 tools in `CONFIRMS`, English only, one action. Per hit it saves one TTFT (~0.75 s Qwen) plus the decoded reply (~25 tokens = 1.9 s Qwen / ~1 s Gemma) = ~2.65 s Qwen, ~1.3 s Gemma.

Concrete plan:

1. `core/src/tools/mod.rs`, near `CONFIRMS` (line 185): replace the flat list with a table that maps tool name to a renderer, e.g. `pub fn say(tool: &str, lang: Lang, args: &Args, result: &str) -> Option<String>`.
   - Tools that already return a one-line result keep returning it (EN).
   - Add the Polish line per tool, picked by `Agent.reply_language` (already set in `Agent::ask`, agent.rs:929 via `language()`).
   - Start with the 30 `CONFIRMS` tools (about 30 Polish strings; use the args to fill values: "Głośność: 50%").
2. Add the "action" tools B: `create_event`, `send_text`, `send_file`, `draft_email`, `open_terminal`, `save_screenshot`, `images_to_pdf`, `write_file`, `edit_file`, `run_app_action`, `save_skill`, `use_skill`, `open_file`, `show_in_files`. Their results are already short and factual. Add the template only where the result is one line.
3. Add the "info" tools C with deterministic formatters of the structured result (calendar events, weather, system info, status, lists). Keep the result lines <= ~300 chars, or truncate to N items plus "and 3 more". Present them as a plain list; do not try to be chatty.
4. In `run_turn` (agent.rs:1337), replace the English-only guard `self.reply_language == Some("English")` with `Some("English") | Some("Polish")` once Polish templates exist, and keep `actions_in(text)==1`. For B/C, raise the 140-char limit and allow `\n`: the current `!done.contains('\n')` and `<=140` exist because the whole result is shown verbatim, so `say()` must produce the short text itself instead of reusing the raw result.
5. Keep the LLM path for D (web/doc/search), for errors, and for ambiguous multi-tool turns. Add an eval variant: `quick_confirm` and a new `templated` variant in `core/eval/variants.json` to check that templated text is judged equal to the model reply by the existing `answer` field checks (`scenarios.json` has `answer` strings such as `["dentist"]`, `["62"]`, `["norris"]`).

Expected: share templated rises from 40% English-only to roughly 40+14+15 = ~69% of the eval mix, Polish included. The gain is in the model above (Qwen -1.26 s, Gemma -0.63 s). Risk: low. A template cannot hallucinate, but it can be stiff.

#### 3.2 Prefill the call skeleton (`continue_final_message`) (lever 3)

Token anatomy of a Qwen call (my reconstruction of the template's XML, tokenized with the Qwen3.5 BPE; `<tool_call>`/`</tool_call>` counted as single special tokens as in the real vocab):

| call | tokens |
|---|---|
| `set_volume(percent=50)` | 22 |
| `set_dark_mode(enabled=true)` | 22 |
| `get_weather(city)` | 22 |
| `media_control(action)` | 22 |
| `open_app(name)` | 20 |
| `set_reminder(text,when)` | 36 |
| `send_file(path,device)` | 48 |
| `create_event(title,start,duration)` | 58 |

Average of the 8: 31 tokens. Of the 22-token calls roughly 16 are fixed scaffolding and about 6 are content. The scaffolding is: header `<tool_call>\n<function=` (5 tokens), `>\n<parameter=`, `>\n`, trailer `\n</parameter>\n</function>\n</tool_call>`.

The reply tool alone costs 18 tokens of wrapper around a 5-token sentence ("Dark mode on."), 23 total. That is 1.4 s of Qwen decode, which streaming (3.5) hides from the user but does not remove.

Idea: put the scaffolding in the prompt instead of decoding it. Prefill runs at 1000 tok/s vs decode 13 tok/s, so ~75x cheaper per token.

Variants:
- (a) Header only, safe: send `messages=[..., {"role":"assistant","content":"<tool_call>\n<function="}]` with `continue_final_message:true`, `tool_choice` auto (cannot be `required`). Saves 5 tokens, ~0.38 s Qwen, ~0.19 s Gemma per call-1. Needs a Gemma variant (`<|tool_call>call:`).
- (b) Predicted tool name, only when a cheap predictor is confident (keyword/group hit, or the FLM `/v1/systemone` classifier from another topic): prefill `<tool_call>\n<function=set_volume>\n<parameter=percent>\n` and let the model write only the value. A single-parameter tool then costs ~3 decoded tokens plus the trailer (~11), instead of 22. About -1.4 s Qwen for `set_volume`-like calls if the trailer is also cut. MY ESTIMATE: needs the parser to stop at `</function>`.
- On a wrong prediction the call is wrong, so (b) needs a verify step or a fall back to the normal path when keyword/embedding confidence is low. Panda has the machinery to measure it: `groups::GROUPS` keyword lists and `Embedder` (groups.rs), plus the eval's `routed` miss count.

Risks and what to check:
- `continue_final_message` is "vLLM extension" in FLM. I verified the code path exists and is aimed at mid-call continuation, but not that Qwen3.5's template round-trips the partial call text (the `at = rendered.rfind(stripped)` search in `chat_continue.cpp:48-60` must find it). Probe: one request through Lemonade and look at `usage.prompt_tokens`.
- It loses xgrammar argument constraints (the grammar only starts at turn start; `rest_handler.cpp:601-606`). Panda's `repair.rs` (`fit`, `parse_loose`) already compensates for bad arguments. The `Turn.forced`/`tool_choice` "required" path used for forced completion can stay as it is.
- It changes the prompt tail after the user message only, so it does not harm the prefix cache.

#### 3.3 "Say" field with forced `tool_choice`: why not

A `say` argument on every tool costs ~13 decoded tokens for a short sentence (measured: `"say":"Okay, I turned on dark mode for you."` = 13 tokens) = ~1.0 s Qwen per action, and adds ~15 tokens x 78 tools = ~1.2k prompt tokens (cached but larger). It also has to be written before the result is known, so it cannot report results (calendar, weather). Templates (3.1) cost 0 decoded tokens and use the real result. Only use a short `say` for tools that need a spoken acknowledgement and have no deterministic template. That is a small set, so not worth schema churn. Existing evidence agrees: Panda already got a measured win from the `reply` tool (Gemma 88/91 vs 85/91, README) and from templating, not from `say`.

#### 3.4 Compact tool-call format (lever 4)

Token counts, same eight calls, Qwen3.5 BPE (scratch tokenizer built from `llama.cpp/models/ggml-vocab-qwen35.gguf`; it reproduces the reference ids in `ggml-vocab-qwen35.gguf.out` for the lines I checked: "Hello world" = 9707 1879, "Äpfel" = 86975 15897 301):

| format | avg tokens/call | vs native |
|---|---|---|
| Qwen native XML (what FLM requires with `tools`) | 31.2 | 0 |
| JSON in `<tool_call>` (Hermes style) | 27.5 | -3.7 |
| compact JSON `{"n":..,"a":{..}}` | 21.8 | -9.4 |
| positional `name arg arg` | 11.2 | -20 |
| Gemma-style `call:name{k:<\|"\|>v<\|"\|>}` (counted with the Qwen BPE; the real Gemma vocab differs) | 32.1 | +0.9 |

Short aliases inside the native XML (`vol`/`p` for `set_volume`/`percent`, etc.) save only ~1 token per call (250 -> 242 over 8 calls), so renaming tools is not worth the accuracy risk. Polish costs more tokens than English: "Włączyłem tryb ciemny." is 10 tokens vs "Dark mode on." 4, "Ustawiłem głośność na 50%." 13 vs 7. Another reason to template instead of generating.

Reaching the 11-token positional form means bypassing FLM's tool API: no `tools`, no grammar, our own parser, and the Qwen XML it was trained on is lost. Only attractive for the Gemma LoRA, since you control the training data there (`tools/flm-convert` exists in the repo). A careful target for the LoRA: train it to emit the native format but over a shorter system prompt/tool list; do not change the format. The saved decode time (-20 tokens) is worth ~0.5 s per call on Gemma, but the retrain and the parser maintenance are real. Rank it last.

#### 3.5 Streaming UX (lever 2)

Today the user sees nothing for a chat reply until EOS:

- Qwen chit-chat: 0.55 + (18 wrapper + 40 text) x 75.8 ms = ~5.0 s to first visible character.
- With streaming of partial arguments: ~0.55 + 12 header tokens x 75.8 ms = ~1.5 s to the first word, ~3.5 s sooner. The total is unchanged.
- Gemma: ~2.5 s -> ~0.8 s (MY ESTIMATE).

Plan:
1. `core/src/flm.rs`, `SseParser`: in addition to accumulating `calls`, emit `StreamEvent::ToolDelta { index, name, args_so_far }` from the `tool_calls` branch (lines 598-621) when a delta arrives.
2. `Agent::stream` (agent.rs:1699): on `ToolDelta` for `name == REPLY`, extract the `"text"` value from the partial JSON string (a small incremental JSON-string scanner; unescape `\"`/`\n`/`\uXXXX`) and call `cb.text(delta)`. At Done, do not call `cb.text(&text)` again if text was already streamed (agent.rs:1087-1097).
3. For real tools, call a new `cb.tool_announced(name)` on the first delta with a name. The window shows the chip ("Setting volume...") ~10 tokens in instead of at EOS plus confirm. `tool_started` still fires on run.
4. Keep `cb.retract()` semantics: the repair/nudge paths retract text already shown. Retract is already used after streamed content (agent.rs:1126-1145), so it exists.
5. TTS later hooks onto the same `text()` callback.

Also feasible: round 0 with `reply_round` could be sent with `tool_choice` auto for requests the keyword router says are chat; this removes the 18-token wrapper (1.4 s Qwen). The README says forcing fixed 3 prompts on Gemma without breaking any, so only do this behind an eval variant.

#### 3.6 Early tool execution (lever 7)

FLM sends argument deltas, but the call is only known complete at `</function>`. Everything after that is `\n</tool_call><|im_end|>` (~3 tokens, ~0.23 s Qwen). Running the tool as soon as the args JSON parses saves at most those 3 tokens, plus overlap with tool time (a slow tool like `web_search` overlaps for just ~0.2 s). Worth doing only together with 3.5 (the parsing is already there) and requires aborting the stream (cancel by closing the connection; unverified, 2.2). Gain: ~0.2 s Qwen, ~0.1 s Gemma. Do not run `Confirm`-risk tools early: wait for Done. This is a small, low-priority change.

#### 3.7 Warm-up, cache hygiene, NPU power (levers 5 and 6)

Cold-prefill cost avoided: 9k tokens / 1340 tok/s = 6.7 s up to 9.8 s at 920 tok/s on Qwen (about 2.5-3 s Gemma, MY ESTIMATE). Triggers I found by reading:

- (a) After `remember`/`forget`/`save_skill` or a Preferences change, the next new chat has a different system message, so the boundary slot misses. `warm()` only runs at model load.
- (b) After any model swap (hand-off, vision model, research writer, `middle_writer`), all slots are gone.
- (c) `connect::known_names()` has a 3 s timeout (context.rs:98-101). If one run times out (e.g. Tailscale or bluetoothctl is slow) and another does not, the machine block differs and the boundary misses. Two agents (the warm agent and the real chat agent) each call it separately.
- (d) A date rollover (`Today:` line) causes one miss per day.
- (e) NPU runtime suspend after 5 s idle (2.4).

Plan:
1. `core/src/flm.rs::Usage` (line 528): add `prefix_hit: Option<bool>`, `prefix_miss_reason: Option<String>` and `matched_tokens`, parsed from `usage.flm_prefix_cache`; add them to `RoundStat` and `rounds.jsonl` (`Agent::record_round`, agent.rs:1485). That makes causes (a)-(d) measurable at once: grep `miss_reason`. Zero risk.
2. Re-warm: in `service.rs`, after `remember`/`forget`/`save_skill`/Preferences changes and after a hand-off returns, call `make_agent().warm()` on a background thread when `!busy` (same pattern as `preload`, lines 655-665). Also warm once at end of every turn when `Usage.cached_tokens < 0.8 * prompt_tokens` was seen on that turn.
3. Make the machine text memoized per service process (not per `Agent`): compute `system_context()` once and reuse it for every `make_agent()` until the date changes. This removes (c). Today `Agent.machine` is per Agent (agent.rs:615-617).
4. Only one in-flight warm: warms queue FIFO behind each other and in front of real requests (FIFO queue, 2.2), so use a flag and skip if a request is running.
5. NPU keep-warm: measure first. Compute from `rounds.jsonl` the median `first_ms` of round-0 requests that came >5 s after the previous round vs <5 s. If the gap is >=150 ms, set the driver autosuspend delay via sysfs (`/sys/bus/pci/devices/<bdf>/power/autosuspend_delay_ms`, or `power/control=on`) from the image's tmpfiles/udev rule (bootc), or send a `max_tokens:1` ping while the user is typing and while a tool runs >4 s. Cost: higher idle power on battery (unmeasured). I did not verify the sysfs path on this hardware.

#### 3.8 Second-call shrinkers for class D (web/doc/search)

For the 12-30% of requests that still need an LLM reply: cap call 2's `max_tokens` (e.g. 120) with the existing `ANSWER_NOW` hint ("a sentence or two", agent.rs:137), and trim tool results before they enter the context (a 1.5k-token result costs ~1.1-1.5 s Qwen to prefill; trimming to 600 tokens saves ~0.7 s). `clip()` exists (agent.rs:335). Small, safe.

#### 3.9 Multi-step (F, 7.5% of mix)

Class F costs 15 s on Qwen in the model (three calls). Encourage parallel calls in one assistant message: FLM supports `parallel_tool_calls` (`chat_constraint.cpp:195-200`) and `run_turn` already loops over `calls`. One prompt example showing two calls in one message could cut a round trip (~1.5-2 s) for chains whose second call does not depend on the first result. The eval has 29 multi-step prompts to test it with. Accuracy impact unknown, test with `variants.json`.

### 4. Caching layout recommendation (summary)

- Keep all 78 tools, fixed order, fixed schema text, at ctx >= 16384. Do not reintroduce routing (2.1).
- The tools block is first in the Qwen3.5 prompt and the boundary slot is the whole system message. Anything volatile in the system message (memory, skills, summary, examples, machine block, date) invalidates the entire 9k-token slot. Mitigation, cheapest first: log `flm_prefix_cache.miss_reason`; re-warm after changes; memoize the machine block.
- Optional structural fix (only if memory/skill edits are frequent): move memory, skills, summary and examples out of the system message into a prefix of the first user message, so the boundary slot (tools + static prompt + stable machine block) survives edits. Cost: ~200-600 extra tokens prefilled on the first turn of each new chat (0.2-0.6 s Qwen). A re-warm after an edit is simpler, so do that first.
- `prefix_slots`: the default 8 is enough (1 boundary + a few end slots). Lemonade cannot raise it (2.3). Do not rely on more than ~3 concurrently active chats keeping end slots.
- Do not spend effort on prefilling the typed text speculatively: the new-token cost is ~30-40 ms and a sub-128-token tail is not saved as a slot.
- Shrinking the static prefix (descriptions of the 78 tools, 7.4k tokens) does not help hit-rate but should shorten cold starts (every cold miss is 6.7-9.8 s) and plausibly lowers the ~0.55 s fixed TTFT (snapshot restore) and per-token KV reads. Unmeasured; MY ESTIMATE of the KV effect: Qwen3.5-4B has few full-attention layers, so at 9k tokens KV reads add only ~10% to a decode step. Measure by comparing `first_ms` (cache hit) with 78 tools vs the 2.5k-token core prompt.

### 5. Code-change plan (file / function level)

All changes are additive and testable through `core/src/fake_flm.rs` and the eval variants.

1. **Log cache diagnostics** (`core/src/flm.rs`, `SseParser::feed` line 560 and `Usage` line 528; `core/src/agent.rs::RoundStat` line 2025 and `record_round`). Parse `usage.flm_prefix_cache.{hit,miss_reason,matched_tokens,slot_boundary}`.
2. **Templated answers** (`core/src/tools/mod.rs::CONFIRMS`, new `say()`; `core/src/agent.rs::run_turn` block at line 1337): described in 3.1. Add a test next to `quick_confirm_ends_a_one_action_turn` (agent.rs:3617) for Polish.
3. **Streaming partial tool arguments** (`flm.rs::SseParser`, `StreamEvent`; `agent.rs::stream` line 1699; `Callbacks` trait line 288: add `tool_announced`): described in 3.5. Gate behind a flag; the app (`app/src/window.rs`) needs a handler for the chip.
4. **Re-warm and shared machine block** (`core/src/service.rs`: `preload` line 644, `make_agent` line 381, plus the tool-run path that changes memory/skills; `core/src/agent.rs::Agent.machine` line 615): described in 3.7.
5. **Skeleton prefill experiment** (`flm.rs::chat_stream_once` line 1170: add optional `continue_final_message` and a trailing assistant message; `agent.rs::stream`): probe first with a single request via Lemonade. Variant in `core/eval/variants.json` named `skeleton` to compare accuracy and `first_ms`/`total_ms` on the 386 prompts.
6. **Early exec** (`agent.rs::run_turn`): only after item 3, low priority.
7. **Parallel-calls prompt example** (`groups.rs::EXAMPLES`, agent.rs `examples_text`): eval variant.
8. **Do not**: add a `say` field, rename tools, or re-introduce routing at 16K.

### 6. Verification gaps and what I could not verify

- The latency numbers for calls, replies and TTFT floor are from the brief plus my model, not new measurements. The Gemma model under-predicts by ~0.8 s vs the eval's 4.0 s; the call-overhead term for Gemma is probably larger than I assumed.
- I could not run the Rust code (no offline crates; `cargo build --offline` fails on `base64`). Tool schema token counts come from the brief (7.4k) and README (~6.5k).
- The Qwen3.5 tokenizer is a re-implementation of byte-level BPE on the llama.cpp test vocab. It matched the reference ids for the lines I compared, but `<tool_call>` and `</tool_call>` are not in that vocab file, so I counted them as single tokens as in the real model. Gemma4 token counts were not measured (different vocab and pre-tokenizer).
- Real-usage frequency of tools, the Polish share, and cache-miss rate are unknown; `rounds.jsonl` on the laptop answers the last two.
- Not verified: that FLM aborts generation when the client closes the stream; that `continue_final_message` works with a partial `<tool_call>` through Lemonade for Qwen3.5 and Gemma4; the NPU autosuspend resume cost; the sysfs path to change it.
- A first attempt installed a PyPI package named `tokenizers` that did not behave like Hugging Face's (version 1.0.0, no `ByteLevel`); I uninstalled it and used my own BPE instead.


---

## D. Models: small-model census for Panda on FLM / XDNA2 (as of 2026-12-19)

Caveats up front
- Local sources (FLM tree at commit cd13ae3f7, 2026-12-18; llama.cpp e922afc6e) were read directly. Paths below are relative to /tmp/claude-0/src/.
- In this sandbox WebFetch/gh/huggingface/arxiv were blocked (network allowlist). All web numbers come from WebSearch result snippets, not from reading the primary pages. Treat them as "vendor-reported, snippet-level"; items I could not confirm are flagged UNVERIFIED.
- Throughput numbers in FLM docs are measured on Strix Halo (128GB) unless noted. Strix has far more DRAM bandwidth than this laptop, so I only use them as RATIOS between models (all NPU-bound the same way) and anchor to the user's measured Qwen3.5-4B 13.2 tok/s.

### 1. Bandwidth model used (MY ESTIMATE)

decode tok/s ~= BW_eff / (active_weight_bytes x 1.18)

- BW_eff = 35 GB/s (brief). The 1.18 factor = KV/state/activation/overhead, calibrated on the one measured point: Qwen3.5-4B, 4.0B params x 0.5625 B/param (Q4_K, 4.5 bit) = 2.25 GB; 35/2.25 = 15.6 tok/s upper bound; measured 13.2 => 85% => factor 1.18.
- This is an UPPER bound; FLM kernels are not purely bandwidth bound (e.g. Inkling-2-Mini reads 1.7GB active but runs slower than Qwen3.5-4B in FLM's own tables). So I rank with the FLM-measured ratio (Section 3) and use the bandwidth number as a ceiling.
- Prefill is compute-bound on NPU (~900-1300 tok/s) and is nearly model-size independent in the FLM tables, so for Panda (7.4k-token schemas, ~60-80 output tokens) switching to a smaller model mostly attacks the decode part.

### 2. FLM catalog (src/model_list.json, 91 families/entries; FastFlowLM/src/model_list.json) - everything <=4B active

Columns: key:tag | quant | file size | default ctx / max_prefill | flags. All `aie2p` (XDNA2). "tools" = `"tools": true` in the catalog (server passes tool schemas). Min FLM version in brackets.

Text/tool-capable candidates
| key:tag | params (total/active) | quant | size | ctx | tool? | notes |
|---|---|---|---|---|---|---|
| qwen3.5:0.8b | 0.8B | Q4_K | 0.80GB | 32768 | NO (label vision,reasoning; no "tools") | think toggleable; [1.0.3] |
| qwen3.5:2b | 2B | Q4_K | 2.0GB | 32768 | YES | think toggleable [1.0.3] |
| qwen3.5:4b | 4B | Q4_K | 4.0GB (footprint 3.2, residency peak 10240MiB) | 32768 | YES | installed |
| qwen3.5-dflash2:4b | 4B+0.5B draft | Q4_K | 0.59GB draft | 32768 | YES | installed; FLM doc: 1.37x mean, 2.5x math (docs/docs/benchmarks/qwen3.5_results.md) |
| qwen3.5-core:4b | 4B | Q4_G128 (lm_head G32) | 3.53GB | 32768 | YES | "core" = HF-pulled alt package, no vision, needs hf token |
| qwen3:{0.6b,1.7b,4b,8b}, qwen3-it:4b (2507), qwen3-tk:4b | | Q4_1 | | 32768 | 4b/8b/it/tk YES; 0.6/1.7 no | older gen |
| gemma4-it:e2b | 5.1B total (PLE tables) / ~2B effective | Q4_1 | 2.0GB | 32768 | YES (+audio, vision) | installed (+LoRA by user) |
| gemma4-it:e4b | 8B total / ~4B eff | Q4_1 | 4.0GB | 32768 | YES | |
| gemma4-mtp:e4b | + 0.08B MTP draft | Q4_1 | 0.16GB | 32768 | YES | speculative; ONLY E4B, there is NO E2B MTP/DFlash in catalog |
| nemotron3.5-bolt:e4b (+ -dflash:e4b) | Gemma4-E4B RL post-train (family "gemma4e") | Q4_1 | 4.0GB (+0.27GB draft) | 32768 | YES | DFlash 1.3-1.9x (docs/docs/benchmarks/nemotron3.5-bolt-dflash_results.md) |
| lfm3:1.7b | 1.7B | Q4_0 | 1.7GB | 32768 | YES | installed; 31/80 vs Qwen 51/80 on Panda eval |
| lfm3-dspark:1.7b | +0.3B draft | Q4_0 | 0.24GB | 32768 | YES | mean 2.0x (code 1.75x), docs/docs/benchmarks/lfm3_results.md |
| lfm2:1.2b/2.6b, lfm2.5-it:1.2b, lfm2.5-tk:1.2b, lfm2.5-core:2.6b | | Q4_0 / G32 | | 32768 | none flagged | older |
| minicpm-v-4.7:1b (+bf16,+q80) | 1B | Q4_K / BF16 / Q8_0 | 2.2/3.2/2.5GB (incl. vision) | 32768 | YES | 63.9 tok/s Strix (Q4_K), 52.4 (Q8_0), 31.1 (BF16) |
| minicpm5:15b-a2.5b | 15B total / 2.5B active MoE | Q4_K, Q8_0 head | 9.21GB | 131072 | YES (think toggleable) | only MoE <=3B-active that fits 16GB RAM; see 4 |
| nanbeige4.1:3b | 3B | Q4_1 | 1.0GB nominal (footprint 2.9) | 8192 | not flagged (reasoning only) | thinking model |
| bonsai:8b | 8B, 1-bit Q1_0 (Qwen3-8B arch) | 1.125 bit/w | 1.17GB | 16384 | docs say YES, catalog lacks "tools":true | no thinking; see 4 |
| phi4-mini-it:4b | 3.8B | Q4_1 | 4.0GB | 32768 | not flagged | |
| llama3.2:{1b,3b}, gemma3:{1b,4b}, qwen2.5-it:3b (tools) | | Q4_x | | | only qwen2.5-3b | old |
| hy-mt2/3 1.8B | translation only | | | | no | not suited |
| d1 / d1-omni / d3 (decision, "System One") | 0.6B-4B | | 0.9-3.4GB | 16-32k | router, not chat | FLM one-pass router; d3-nano 2B, d3-mini 4B; covered by another topic |
| qwen3.5-oga-hipep, gemma4-oga-hipep etc. | | | | | | GPU (OGA "hipep") packages, 7-70GB, iGPU path, not NPU; irrelevant for 840M |

Too big / not usable here (verified sizes): inkling-2:mini 26B-A3B 17.27GB; gemma4-it:26b-a4b 18.2GB; qwen3.6-moe 35B-A3B 35GB (core 21.3GB); qwen4 35B-A3B 45GB (lowmem 38GB); flint1.1 40B-A2.5B 23.6GB; hy-memory 30B-A3B 17.9GB; minicpm-v-4.7-moe 35B 22GB. All > 16GB RAM total (user said 14GB usable).

NOT in the FLM catalog at all (checked model_list.json + docs/models.md): SmolLM3, Granite 4, Phi-4-mini-flash, LFM2.5-8B-A1B, MiniCPM5-2B, FunctionGemma, xLAM, Hammer, ToolACE, Arch-Function, Qwen3.5 0.8B tool-flag. No "Qwen3.8/Qwen4 small" dense sizes exist in the catalog (only 27B and 35B-A3B); web search also found no Qwen4/3.8 small release (the 0.8/2/4/9B are Qwen3.5, 2026-03-02).

### 3. Speed ranking (FLM benchmark docs, Strix Halo, decode @1k ctx) and projection to THIS laptop

Source of numbers: FastFlowLM/docs/docs/benchmarks/*_results.md (qwen3.5, gemma4, lfm3, lfm2, minicpm5, minicpm-v-4.7, bonsai, nanbeige4.1, phi4, llama3, inkling, qwen3). Different files were measured on different FLM versions, so cross-file ratios have ~+-15% noise.

Projection = 13.2 tok/s (user's measured Qwen3.5-4B) x (model tok/s / 15.9), where 15.9 = Qwen3.5-4B in the same v0.9.38 table. (Note v1.0.15 raised Qwen3.5-4B Strix to 18.81, so projections for rows from newer docs are ~0.8-0.85x of what is shown if you anchor to the new number; I show the range where it matters.)

| model | Strix tok/s @1k | ratio vs Q3.5-4B | projected here | bandwidth ceiling (35GB/s, section 1) |
|---|---|---|---|---|
| Qwen3.5-0.8B | 44.8 | 2.8x | ~37 | 0.8B x .5625 = .45GB -> 66 |
| LFM3-1.7B | 41 | 2.6x | ~34 | 1.7B x .5625 -> 37 |
| MiniCPM-V-4.7-1B (Q4_K) | 63.9 | 4.0x | ~53 | |
| Bonsai-8B (1-bit) | 33.5 (v1.0.17) | 2.1x | ~22-28 | 1.17GB -> 25 (so likely ~22-25, compute/dequant-bound near BW) |
| Qwen3.5-2B | 28.9 | 1.82x | ~24 | 2B x .5625 = 1.13GB -> 26 |
| Llama-3.2-3B | 26.3 | 1.65x | ~22 | |
| MiniCPM5-15B-A2.5B (MoE) | 24.9 (v1.0.15) / 28.9 (Krackan, v1.0.16, AC) | 1.3-1.57x | ~17-21 | 2.5B x .5625 = 1.41GB -> 21 |
| Gemma 4 E2B | 22.6 | 1.42x | ~19 (user's ft ~2x faster end-to-end than Qwen on requests, consistent after accounting fewer output tokens) | |
| Nanbeige4.1-3B | 23.5 | 1.48x | ~19 | thinking model; not useful |
| Phi-4-mini | 21.8 | 1.37x | ~18 | |
| Qwen3.5-4B | 15.9 | 1.0 | 13.2 (measured) | 15.6 |
| Gemma 4 E4B / Bolt E4B | 12.6-12.8 | 0.8x | ~10.5 | Bolt+DFlash 17.9 @1k Strix (1.4x), only 1.33x @4k |
| Inkling-2-Mini 26B-A3B | 11.6 | 0.73x | ~9.6 and DOES NOT FIT (17.3GB) | 3B x .5625=1.7GB -> 17 (kernel overhead makes real < ceiling) |

Key point re: "MoE with ~1B active": Inkling-2-Mini has 3B active (doc: 26B-A3B), so bytes/token (~1.7GB) is lower than 4B (2.25GB) and the ceiling is higher (17 vs 15.6), but FLM measures it SLOWER than Qwen3.5-4B (11.6 vs 15.9 on Strix) and the 17.27GB weights exceed 16GB RAM. Even if RAM were available the experiment says it would not beat 4B. Verified from docs/docs/benchmarks/inkling_results.md and model_list.json (inkling-2:mini).

### 4. Candidate deep-dives

#### 4.1 MiniCPM5-15B-A2.5B (FLM-supported MoE, tool-calling) - the only "MoE small-active" that is runnable
- Catalog: 9.21GB file, Q4_K body + Q8_0 head (imatrix), ctx 131072, tools true, think toggleable (model_list.json minicpm5; docs/docs/models/minicpm.md:155-183).
- Speed: Krackan Point (Ryzen AI 7 350, 24GB LPDDR5X, Linux kernel 7.3, FLM v1.0.16, AC, Performance): decode 28.88/27.54/25.68/22.29/18.34/12.98 tok/s at 1k/2k/4k/8k/16k/32k; prefill 935/1090/1139/997 tok/s; TTFT 1.05s@1k, 1.79s@2k, 3.41s@4k (docs/docs/benchmarks/minicpm5_results.md, Krackan section). Same silicon class as this laptop but with ~2-3x the DRAM bandwidth of a single DDR5 stick, so expect lower here (my range 17-21 on battery; Qwen3.5-4B is 13.2 there).
- RAM: at `-c 8192` peak RSS 10.35GiB, default 11.73GiB; ~10.5GiB RssShmem + 1.2GiB RssAnon at 32k (same doc). On a 16GB single-stick machine with GNOME + Lemonade that leaves ~2-3GiB; tight and not coexisting with a second model. Lemonade pins ctx 16384 (brief), which is within the measured config.
- Accuracy (vendor-reported via search snippets, UNVERIFIED column alignment): BFCL v4 ~65.1 for 15B-A2.5B, tau3-bench Retail ~81.6, avg 64.4 vs Qwen3.6-35B-A3B 59.9, mostly thinking mode. Source snippets: huggingface.co/openbmb/MiniCPM5-15B-A2.5B via WebSearch. Polish: no evidence found.
- Verdict: ~1.3-1.6x faster decode than Qwen3.5-4B and a claimed BFCL v4 >= Qwen3.5-4B (56.8) - it can plausibly beat Qwen on BOTH axes, but does not beat Gemma E2B-ft on speed (E2B ~19 vs 17-21 here: a wash), costs 10GiB RAM, and has no Polish evidence. Worth a 1-day eval run (flm pull minicpm5:15b-a2.5b through Lemonade), with thinking OFF. Effort: low. Works today: yes (v1.0.15+; user has 1.0.17).

#### 4.2 Qwen3.5-2B (FLM-supported, tools true) - best "one lever" candidate
- Strix 28.9 tok/s vs E2B 22.6 vs 4B 15.9: 1.28x faster than Gemma E2B and 1.82x faster than 4B. Hybrid gated-delta-net => decode degrades slowly with ctx (17.98 @32k vs 28.92 @1k).
- Stock quality is lower: BFCL v4 43.6 (2B) vs 56.8 (4B) in the MiniCPM5 comparison table; Qwen's own card (snippet) shows 2B BFCL-V4 43.6 / TAU2 48.8 and 4B 50.3 / 79.9 (thinking mode; non-thinking not found). 0.8B: 25.3 / 11.6. Gemma-4-E2B-it BFCL v4 36.6, tau2 24.5 (Google card; E4B 42.2). So the stock 2B already beats stock E2B on BFCL v4 (43.6 vs 36.6) and on tau2 (48.8 vs 24.5), and is faster.
- Therefore Qwen3.5-2B + our LoRA is the likeliest model to beat BOTH Qwen3.5-4B (latency) and Gemma E2B-ft (latency, equal or better accuracy since the user's E2B-ft already reaches 349/386 from a weaker base). MY ESTIMATE: ft 2B reaches the 4B's 341/386 +-10 on the 386-scenario set at ~24 tok/s => ~2.7-3.2s/req vs 4.0s (Gemma ft) and 6.4s (Qwen 4B), assuming ~70 output tokens per call. Prefill is roughly model-independent (~900-1300 tok/s), so the saving comes from decode only: 70 tok / 24 = 2.9s vs 70/19 = 3.7s (E2B) vs 70/13.2 = 5.3s (4B).
- Polish: Qwen3.5 advertises 201 languages (snippet from news coverage); 4B MMLU-ProX 71.5 (29-language average, Polish not broken out). No per-language Polish number found for 2B.

#### 4.3 Bonsai-8B 1-bit (FLM v1.0.17, new)
- Qwen3-8B architecture, every weight 1 bit + FP16 scale/128 (1.125 bpw), 1.17GB file, no thinking, tool calling "Yes" in docs/docs/models/bonsai.md:11-15 (but catalog entry lacks `"tools": true`, check that Lemonade/FLM actually injects tools for it). Strix 33.5 tok/s @1k = 2.1x Qwen3.5-4B; prefill 1547 tok/s @1k (best of any model in the tables).
- Vendor BFCL ~65.7 (vs LFM2-8B 62.0) in HF GGUF card per snippet; a third-party page says 59.8 vs 81.0 for Qwen3-8B FP16 (UNVERIFIED either way). Base is Qwen3-8B which has Polish among 119 languages; 1-bit likely hurts Polish and long schemas more than English (no evidence).
- Verdict: cheap to test (flm pull bonsai:8b, RAM footprint 5.1GB), ceiling ~25 tok/s by bandwidth. High variance candidate: could be the 8B-quality-at-2B-speed outlier or fail on strict JSON. Works today: yes.

#### 4.4 LFM3-1.7B (+DSpark) and other small FLM models
- LFM3-1.7B measured by the user 31/80 vs Qwen 51/80. Stock LFM family: LFM2.5-2.6B BFCL v4 61.1 in the MiniCPM table (so LFM is not weak at tool calling in general, the 31/80 is likely a Panda-format/schema-size or 78-tool issue); LFM2.5-8B-A1B: 1.5B active (8.3B total), BFCL v4 49.73, tau2 Telecom 88.07, Retail 39.82 (HF card via snippet) - NOT in FLM (lfm2/lfm3 engines have no MoE code: grep for moe/num_experts in flm-dev-kit/FLM_DLL/detail/lfm2_npu and lfm3_npu returned nothing), so it is the real "~1B active, 4.7GB" model but cannot run on NPU without AMD engine work.
- LFM3-DSpark: mean 2.0x (open chat 1.2x, code 1.75x, math 2.8x; docs/docs/benchmarks/lfm3_results.md). Tool-call JSON is code-like and highly predictable, so 1.7-2x is plausible => ~34 x 1.7 = ~58 tok/s projected; converter exists (flm-dev-kit/FLM_Q4NX_Converter/convert_lfm3_dspark.py, configs/lfm3_dspark.json). Accuracy is the problem (31/80); a LoRA/full fine-tune of LFM3-1.7B on our scenarios + DSpark could be the fastest overall (~60 tok/s) but the draft is trained against the BASE model, so after fine-tune acceptance drops (UNVERIFIED, MY ESTIMATE: 10-25% lower acceptance).
- Qwen3.5-0.8B: no "tools" flag in catalog, BFCL v4 25.3, tau2 11.6 => only useful as a fine-tuned narrow router; poor Polish expected.
- MiniCPM-V-4.7-1B: 63.9 tok/s, tools true; vision LM; no tool/Polish benchmark found. Cheap test.
- Nanbeige4.1-3B: BFCL v4 56.50, tau2 48.57 (HF card via snippet), English+Chinese only, reasoning model => rejects Polish and latency (it thinks).
- Phi-4-mini, Llama-3.2-3B, Gemma3: older, weak tool calling, no flag. Skip.

#### 4.5 Models with tool-calling specialist heritage (none FLM-supported)
- FunctionGemma 270M (Google, Gemma3 arch): base BFCL Simple 61.6, Multiple 63.5, Parallel 39.0, Live Simple 36.2, Irrelevance 73.7; 58% -> 85% after fine-tune on Mobile Actions (Google card / blog via snippet). 270M => ~0.15GB Q4 => bandwidth ceiling >100 tok/s. FLM has a gemma3 engine ("Gemma3-1B-NPU2", gemma_text_npu) and converter config gemma3.json, but 270M dims (hidden 640) vs engine tile constraints UNVERIFIED => needs test; cannot do 78 schemas + Polish reliably as is, but as a "stage-1 router/arg extractor" fine-tuned model it is the fastest imaginable. Effort: high-uncertain.
- xLAM-2, Hammer, ToolACE, Arch-Function: no FLM support and not found in catalog; xLAM data (APIGen-MT) is the training data used in NeMo FunctionGemma recipe (snippet). Use as SFT data, not as model.
- Granite 4.0 1B (H-1B): BFCLv3 54.8 (IBM, via snippet) but not FLM-supported (hybrid Mamba2 arch, no engine).
- MiniCPM5-2B (dense, 2.52B, Llama arch, 42 layers, 16Q/2KV heads, head_dim 128, vocab 130,560 untied, hidden 2048 per third-party cards): vendor table BFCL v4 66.6 vs Qwen3.5-4B 56.8, Qwen3.5-2B 43.6, LFM2.5-2.6B 61.1, Gemma-4-E2B 36.6; tau2 Telecom 97.1; IFEval 86.7; "beats Qwen3.5-4B on average 53.9 vs 51.1" (critical review: MMLU-Pro 70.8 vs 78.0). Languages listed en,zh on one GGUF card, no Polish evidence. NOT in FLM catalog, and NOT trivially convertible: flm-dev-kit/FLM_DLL/detail/llama_npu/llama_model_def.hpp:122-141 hard-codes `D==2048 -> inv_freq_1b + mha_d64_q4` (head_dim 64, Llama-3 rope table) and throws "Unsupported hidden size" otherwise; MiniCPM5-2B has head_dim 128, theta 5e6. The `hunyuan_npu` engine is config-driven (head_dim read from config, rope_theta from config) and is "a plain Llama-shaped GQA decoder" (hunyuan_model_def.hpp:8-18) but applies QK-norm after RoPE which MiniCPM5-2B does not have; an AMD-side engine change would be needed. llama.cpp's MiniCPM5 converter only registers `MiniCPM5MoEForCausalLM` (llama.cpp conversion/minicpm.py:64), the 2B would go through the Llama path. Bandwidth math: (1.98B + 0.267B head) x .5625 = 1.27GB => 35/(1.27x1.18) = 23 tok/s ceiling (~1.75x Qwen3.5-4B). It would be the best accuracy/latency model if FLM added it: file an issue / ask AMD (FLM adds models rapidly: Sweep, Hy-MT, MiniCPM5 MoE all in last months).

#### 4.6 Gemma 4 E2B vs Qwen3.5-4B base tool numbers, for context
- BFCL v4 (OpenBMB comparison row): MiniCPM5-2B 66.6 | LFM2.5-2.6B 61.1 | Qwen3.5-2B 43.6 | Gemma-4-E2B-it 36.6 | Qwen3.5-4B 56.8.
- tau2: Gemma E2B 24.5, E4B 42.2, 12B 69.0, 26B-A4B 68.2 (Google card); Qwen3.5-4B 79.9 thinking (Qwen card snippet) but 61.74 in NVIDIA's table vs Bolt E4B 52.32 and Gemma E4B 38.72 (hackernoon/third-party snippet of NVIDIA report). Nemotron-3.5-Bolt-E4B is an RL post-train of Gemma4-E4B (NVIDIA technical report snippet) and is already installable (nemotron3.5-bolt:e4b) - same speed as Gemma E4B (12.8 tok/s Strix), better tool-use RL, but E4B is slower than Qwen3.5-4B.
- Gemma E2B fine-tunes: community LoRA examples exist (E2B mobile-actions with 200 samples; E4B CloudSurf BFCL V4 34.81 stock -> +20.9 self-reported) - supports the idea that LoRA lifts these models a lot; no official numbers.

### 5. Polish evidence (what exists)
- No benchmark found that reports Qwen3.5-2B/4B, Gemma-4-E2B, MiniCPM5 or LFM3 on Polish text-only tasks (LLMzSzŁ, Open PL LLM Leaderboard, KLEJ, PL-MTEB). The Codesota "Polish LLM" tracker (codesota.com/polish-llm, May 2026) lists PLCC, CPTU-Bench, Open PL LLM Leaderboard etc. but my snippet was cut off before small-model rows. PoVisLE (Polish VLM eval, arXiv 2608.07763): Qwen3.5-9B thinking 49.54, Gemma-4-31B-it 72.51 (multimodal, not directly relevant).
- Language coverage claims: Qwen3.5 "201 languages and dialects"; Gemma 4 140+ languages (Google card, UNVERIFIED snippet); Nanbeige4.1 English/Chinese only; MiniCPM5-2B en/zh listed on one card; LFM family: Polish not among documented languages (UNVERIFIED).
- Dedicated Polish: Bielik v3 1.5B / 4.5B (arXiv 2505.02550) are good at Polish text but have no tool-calling training and are not on FLM; I could not confirm their base architecture (if Qwen2.5-derived, FLM's qwen2 engine + configs/qwen2.json might load it - UNVERIFIED). Not recommended for tool use; at most for Polish reply generation.
- Practical consequence: for Panda the Polish risk sits in argument extraction (names, dates, "jutro o 15") and the reply; the user's own 386-scenario eval (Polish+English) is the only reliable measure. Keep Polish scenarios in the fine-tune data.

### 6. Fine-tuning / distillation plan and what FLM's converter supports

What FLM can load without engine work: any fine-tune whose architecture is one of the existing engines with matching dims. Converter families (flm-dev-kit/FLM_Q4NX_Converter/README.md:12-27 and configs/): gemma3, gemma4 (+12B, MoE, MTP), gpt-oss, hunyuan dense, bonsai, lfm2, lfm3 (+dspark), llama, phi4, qwen2/2.5, qwen2vl, qwen3, qwen3vl, qwen3.5 (0.8/2/4/9/27B, A3B, omni), qwen3.8 27B, qwen4 A3B, minicpm5_moe, minicpm_v 1B, nanbeige, d1/d3, DFlash drafts.

Pipeline (documented in README.md:817-840 "Verifying a Qwen3.5-family conversion" and 214-330 "Step-by-Step Converting and Registering Custom FLM Models"):
1. LoRA SFT on HF checkpoint Qwen/Qwen3.5-2B (or 0.8B), merge adapter into bf16 weights.
2. `python llama.cpp/convert_hf_to_gguf.py merged/ --outtype bf16` (llama.cpp supports `qwen35` arch: src/llama-arch.cpp:46, conversion/qwen.py has Qwen3_5 classes), then `llama-quantize ... Q4_K` (config default_tensor_type Q4_K, configs/qwen3.5_2b.json).
3. `python convert.py -i Qwen3.5-2B-ft-Q4_K.gguf -o out/` (family auto-detected from geometry; `-f` only for custom names). Verify: `python check_qwen35_family.py --hf <merged HF dir> --q4nx out/model.q4nx --layers all`. Converter dequantizes/re-quantizes if the GGUF quant differs; best from BF16/Q8_0 source (README.md:~140-160) - so quantize from BF16 GGUF directly via convert.py if it accepts BF16 (it accepts "BF16, FP16, Q8_0 sources" per the note) to avoid double quantization error.
4. Option 1: overwrite model.q4nx in ~/.config/flm/models/Qwen3.5-2B-NPU2/ (keep config.json, tokenizer*.json, chat_template.jinja; vision weights stay separate `vision_weight.q4nx`); Option 2: copy the folder, rename, and add an entry to /opt/fastflowlm/share/flm/model_list.json (README.md ~290-350). Whether Lemonade picks custom FLM models from that JSON without code change: UNVERIFIED (user already does this for Gemma+LoRA, reuse that recipe).
5. A DFlash/MTP draft for the fine-tuned target is NOT needed to ship; Qwen3.5-4B-DFlash2 gives only 1.37x mean and the user measured it worse at 9k ctx.

Training recipe (MY ESTIMATE where not cited):
- Teacher = Qwen3.5-4B (or 9B) served by FLM, thinking off, temp 0.2 (as production) to label prompts; generate prompts synthetically in PL+EN per tool group; use the eval harness (core/src/eval.rs, core/eval/) as a rejection-sampling filter so only verified-correct tool calls (and "no-tool" refusals / clarify cases) are kept. Mix: ~60% single-tool, 15% multi-tool selection among routed groups, 15% no-call/clarify, 10% second-call reply. Held out: the existing 386 scenarios must NOT be in training (use as test only, or generate disjoint paraphrases), otherwise the 349/386-style numbers are inflated.
- Train on the exact production prompt format (lean system prompt + routed tool JSON for the group(s)); mask loss to assistant tokens; ~3-8k examples, 2-3 epochs, LoRA r=32-64 on all linear layers, lr 1e-4-2e-4.
- Hardware: Unsloth lists bf16 LoRA VRAM 0.8B: 3GB, 2B: 5GB, 4B: 10GB (Unsloth Qwen3.5 guide via snippet) => 2B fits a T4 16GB easily, 4B fits only with short sequences. T4/P100 have no bf16: Unsloth falls back to fp16 which can give NaN grad norms (Unsloth Qwen4 page, may apply) => use fp32 LoRA params with fp16 autocast. Unsloth warns Qwen3.5's Triton delta-net kernels (flash-linear-attention>=0.4.2, causal_conv1d) compile slowly on T4 and recommends against 4-bit QLoRA for Qwen3.5. P100 (sm_60) likely cannot run the Triton kernels at all (MY ESTIMATE; Triton targets >=sm_70/75) => prefer 2xT4 on Kaggle. Prompt length of ~2-3k tokens x batch 1-2 with gradient checkpointing; 5k examples x 3 epochs x 2.5k tokens = 37M tokens, T4 roughly 1.5-3k tok/s for a 2B with checkpointing => 4-7 hours (MY ESTIMATE), fits within Kaggle's 9h session; 4B would not.
- Distil 4B->2B reasoning: skip thinking traces; student learns the final tool-call string only (production runs thinking off).
- Also possible: DPO/rejection on failures list from the 37 eval misses (386-349) for Gemma-ft.

### 7. Ranked levers (model axis)

1. Fine-tune Qwen3.5-2B on the Panda tool-calling distribution (FLM-native, tools true, converter documented). Speedup: decode 13.2 -> ~24 tok/s (1.8x); on a ~70-token output call that is -2.4s/call, ~-3.2s/request incl. second call (MY ESTIMATE ~6.4s -> ~3.0-3.4s); vs Gemma ft ~4.0s => ~1.2-1.3x faster. Accuracy risk: medium (stock 2B 43.6 BFCL v4 vs 4B 56.8; ft usually closes most of the gap on a closed tool set; Gemma E2B from 36.6 reached 349/386 so 2B starting higher should match). Effort: 2-4 days (data gen, 1 Kaggle T4 run, convert, eval). Works today: yes, all tooling exists.
2. Zero-effort bake-off on this laptop of already-supported candidates through the existing eval: minicpm5:15b-a2.5b (thinking off), bonsai:8b, qwen3.5:2b stock, nemotron3.5-bolt:e4b, minicpm-v-4.7:1b. Cost: <1 day. MiniCPM5-15B-A2.5B is the only one with a credible chance of beating Qwen3.5-4B accuracy while being ~1.3-1.5x faster (RAM 10-11.7GiB risk). Bonsai could be 1.7-2x faster than 4B with 8B-class base.
3. Fine-tune Gemma E2B further / keep (current track): 19 tok/s; no MTP/DFlash draft exists for E2B (catalog has E4B only), so no speculative path. Lower ceiling than #1.
4. LFM3-1.7B + DSpark fine-tune: highest raw speed (~34 tok/s plain, ~58 with spec) but starting accuracy 31/80 and draft mismatch risk. High effort, high variance; consider only if #1 misses the latency target.
5. Ask AMD/FLM to add MiniCPM5-2B (dense, BFCL v4 66.6 vendor) or LFM2.5-8B-A1B (1.5B active): best potential, not available (requires engine change; llama_model_def.hpp:122-141 shows why not drop-in).
6. FunctionGemma-270M as a fine-tuned first-stage router: speculative; engine fit unverified.
Not recommended: Inkling-2-Mini / Gemma4-26B-A4B / Qwen3.6-35B-A3B / Qwen4 (do not fit 16GB, and FLM-measured decode is slower than or equal to 4B); Nanbeige4.1 (thinks, en/zh); Phi-4-mini; Llama 3.2; Granite 4 (no engine); Qwen3.5-0.8B (25 BFCL, no tools flag).

Answer to "model that beats both Qwen3.5-4B and Gemma4 E2B-ft on tool-call latency": on current FLM, Qwen3.5-2B (fine-tuned) is the one that is both faster than E2B (28.9 vs 22.6 tok/s Strix) and starts from a higher tool-calling base (BFCL v4 43.6 vs 36.6). MoE with ~1B active: none FLM-supported (LFM2.5-8B-A1B is not in the engine; MiniCPM5-15B-A2.5B is 2.5B active and lands between 4B and E2B in speed).


---

## E. Hardware / OS levers for XDNA2 decode (Ryzen AI 5 340, 16 GB single DDR5 stick, Linux, FLM 1.0.17 via Lemonade)

Date 2026-12-19. Evidence tags: [CODE] = read in /tmp/claude-0/src, [ISSUE] = GitHub issue page fetched, [DOC] = FLM docs in repo, [EST] = MY ESTIMATE (math shown), [UNVERIFIED].
Network limits during this research: kernel.org, arxiv.org, amd.com, phoronix.com, fastflow-page.pages.dev were NOT resolvable (blocked). GitHub issue pages via WebFetch worked; `gh api` only worked for search, not for reading issue bodies on ROCm/FastFlowLM. Reddit/Level1Techs/Phoronix were not reachable, so no forum data from them.

### 0. Headline findings

1. **FLM does nothing about power mode on Linux.** `utils::require_npu_device()` only calls `configure_power_mode()` (which shells out to `xrt-smi configure --pmode`) inside `#ifdef _WIN32`; on Linux it does `(void)power_mode;` [CODE: /tmp/claude-0/src/FastFlowLM/src/common/npu_device.cpp:29-31, 81-114, 118-140]. So `--pmode` is a no-op on Linux, and Lemonade cannot pass it anyway. The driver can still be set directly, as root, with `xrt-smi configure --pmode <mode>` (see section 2). The mode is stored in the driver (`ndev->pw_mode`) and survives runtime suspend/resume [CODE: aie2_pm.c:41-70, aie2_pm.c:80]. Both facts mean a one-shot systemd unit run as root before lemond is enough.
2. **Default driver mode already = max DPM for FLM**, because FLM passes no QoS (gops/fps/latency), and `set_dpm_level()` then picks `max_dpm_level` [CODE: aie2_solver.c:113-135]. The `performance` mode (POWER_MODE_HIGH) selects the same max DPM; the only extra thing `turbo` does is disable NPU clock gating (aie2_pm.c:88-110). Measured gain of turbo on Linux is small: +0.1% decode / +3% prefill (qwen3.5:2b, #514), "about +5% for ~4 W more" (comment on #514), +7.7% decode on a 35B MoE (#629). [ISSUE]
3. **The most source-backed idle-related lever is runtime suspend.** Out-of-tree driver autosuspends the NPU after 5000 ms idle (`AMDXDNA_AUTOSUSPEND_DELAY 5000`, amdxdna_pm.c:13). Runtime suspend = `aie2_hw_stop` (firmware/SMU/PSP powered down, DPM set to 0 in `aie2_smu_fini`), and runtime resume = full `aie2_hw_start` (PCI enable, mailbox create, `aie_smu_init`, `aie_psp_start` firmware load, mgmt channel, then restart of all hw contexts) [CODE: aie2_pci.c:353-448, 488-548, 1597-1600; aie2_pci.c: `aie2_smu_fini` calls set_dpm(…,0)]. Every user request after >5 s of idle therefore pays a firmware reload plus a clock ramp. Fix: `echo on > /sys/bus/pci/devices/<BDF>/power/control` (maintainer-suggested in #1548; "0 resumes" in #1805 reproducer) or a very long `power/autosuspend_delay_ms`. This is a first-token-latency lever, not a tok/s lever.
4. **Clock ramp after a DPM increase takes seconds.** Driver comment/constant: `AIE2_DPM_SETTLE_DELAY_MS 3500` "Time for the NPU clock to ramp to a power-override DPM level" [CODE: aie2_pm.c:16-17, 138-144; amdxdna_drm.c:251-272 msleeps 3.5 s in the SET_STATE ioctl]. Issue #1306: first `xrt-smi validate` right after modprobe gave 21.3 TOPS instead of 51.0 TOPS (2.4x slower) because the clock was still ramping; fixed by waiting for settle [ISSUE]. Implication [EST]: the first request after a resume can run at roughly half speed for a few seconds, so keep the device resumed (power/control=on) if first-request speed matters.
5. **The "dual-channel Krackan Linux runs at half official speed" report is ROCm/FastFlowLM #629 (plus #625).** Ryzen AI 7 350 mini-PC, 2x32 GB DDR5-5600 verified dual channel, host sysbench read ~90 GB/s, kernel 7.0.0-28, DKMS amdxdna 2.21.260102.53, fw 1.1.2.64, FLM 0.9.45, EPP=performance, memlock unlimited, `iommu.passthrough=1`. Decode only ~50% of published (35B MoE and a dense 1B alike), prefill 70-85% of published; turbo +7.7%; implied NPU read bandwidth ~23 GB/s. Reporter ruled out DRAM config, memlock, IOMMU translation, governor, driver, firmware, power mode, context size. Root cause never found; no maintainer reply [ISSUE https://github.com/ROCm/FastFlowLM/issues/629, /625]. The only discriminating clue is in #625: `xrt-smi validate` throughput test on that machine was ~46K op/s versus ~77K op/s (88K turbo) on another Ryzen AI 350 machine with the same DDR5-5600 CL40, and the second machine matched published FLM numbers. That points at host-side dispatch latency (CPU/BIOS power limits/firmware), not DRAM channels. Use it as a health check on this laptop (section 7).
6. **This laptop is probably DDR-bound on battery; a 2nd identical stick should help materially (my central estimate +30-45%).** Math in section 1.
7. **Strong non-obvious candidate: host-side dispatch cost per token.** #636 (Windows, external instrumentation, author later caveats the hook overhead) counted ~3064 XRT calls per token and ~60 ms/token CPU dispatch; #629 hypothesizes ~1 ms/layer/token host cost. If true on Linux, CPU governor/EPP/core choice (Zen5 vs Zen5c core) affects decode directly. See section 5 and measure with `top -H`/turbostat before acting. [UNVERIFIED for Linux]

---

### 1. Real measured XDNA2 decode vs memory configuration

#### Published FLM numbers (our baseline for "what dual channel gives")
- Qwen3.5-4B decode, Test System 1 = Ryzen AI 7 350 (Kraken Point) 32 GB, FLM v0.9.38, Performance mode: 15.9 / 15.6 / 15.02 / 14.03 / 12.35 / 9.98 tok/s at 1k/2k/4k/8k/16k/32k ctx. 2B: 28.92 at 1k; 0.8B: 44.83; 9B: 9.9. [DOC: /tmp/claude-0/src/FastFlowLM/docs/docs/benchmarks/qwen3.5_results.md:23-41]. Memory type/channels of that system are not stated (the page says only "32 GB DRAM").
- Same page, Test System 2 = Strix Halo 64 GB (256-bit LPDDR5X), Linux, 4B decode v1.0.14 -> v1.0.15: 15.17 -> 18.81 tok/s at 1k (1.24x), 11.79 -> 13.93 at 16k [DOC: qwen3.5_results.md:82-95]. Decoding changes in v1.0.15 were a 4-bit output projection and overlapped weight transfers. v1.0.17 notes: decoding unchanged for plain 4B, prefill 1.47x faster [DOC: same file, "Coming in v1.0.17"].
- Our laptop: 13.2 tok/s decode (battery, single channel, ~1k ctx) per BRIEF.

#### Cross-system observations
- Strix Halo has ~3x the DRAM bandwidth of Krackan dual-channel, yet only reaches 18.8 tok/s on 4B. So above some DRAM bandwidth, decode is limited by the NPU (DMA/dispatch/compute), not DRAM. FLM's own site (via search snippet, not fetched) says the NPU sees ~60 GB/s vs ~125 GB/s for the iGPU [search result: fastflow-page.pages.dev how-it-works; UNVERIFIED, host blocked].
- Counter-evidence that the NPU DMA can exceed 60 GB/s: amd/xdna-driver #1817 reports on a Krackan Point under Linux with 2 MB (THP) pages: read stream 96.9 GB/s, gather of 256 B rows 89.6 GB/s (Windows 4 KB pages: 81.0 / 15.6 GB/s) [ISSUE https://github.com/amd/xdna-driver/issues/1817]. Those are microbenchmarks with 16 DMA channels, not FLM.
- Windows datapoint on LPDDR5X-7500 quad (Ryzen AI 7 PRO 350): qwen3.5:4b decode 10.1 tok/s vs published 15.0 (67%) [ISSUE #625 comment by huveewomg]. So even a high-bandwidth LPDDR5X laptop on Windows under-delivers; memory bandwidth alone does not predict decode.
- Krackan, dual-channel DDR5-5600 2x32 GB, Linux Mint, FLM v1.0.16, "qwen4" plain decode 14-16 tok/s at 1k-32k; DFlash2 gives no speedup [ISSUE #1362 https://github.com/ROCm/FastFlowLM/issues/1362]. (qwen4 model size unknown here.)
- No source found that measures the same machine single- vs dual-channel with FLM. No Phoronix/Reddit/Level1Techs hit was reachable. This A/B is the missing piece; I recommend running it (or at least the AC/battery A/B) before buying.

#### Bandwidth math (bandwidth-bound decode: tok/s ~ eff_bw / bytes_per_token)
Memory-controller facts (from AMD spec snippets in search results, not fetched from amd.com): Ryzen AI 5 340 lists DDR5-5600 or LPDDR5X-8000, "dual-channel", 89.6 GB/s peak (DDR5-5600 x 128 bit). One DDR5 SODIMM = 2x32-bit subchannels = a 64-bit bus, so a single stick = 44.8 GB/s peak (5600 MT/s x 8 B). Dual-channel needs two sticks (or soldered x128 LPDDR5X). Also: Strix Point platforms are limited to 2 DIMMs at 5600 (1DPC) per Tom's Hardware snippet [UNVERIFIED].

Bytes per decoded token (weights streamed once per token; footprint from catalog `size`/`footprint` in /tmp/claude-0/src/FastFlowLM/src/model_list.json): Qwen3.5-4B-NPU2 footprint 3.2 GB; 2B 1.9 GB; 9B 7.6 GB; Gemma4-E2B footprint 5.6 GB (but PLE/embedding tables are not streamed per token, effective streamed weights ~2B params 4-bit ~1.1-1.5 GB [EST]).
- Our 4B: 13.2 tok/s x 3.2 GB = 42 GB/s upper bound; subtracting ~0.3 GB embedding table that is not read per token -> ~38 GB/s [EST]. That is 85-94% of the single-channel DDR5-5600 peak of 44.8 GB/s. A real SoC rarely sustains more than ~85-90% of peak, and the iGPU/CPU/KV traffic also share it. Conclusion [EST]: this laptop is at, or very near, the single-channel DRAM ceiling. So raising NPU clocks (turbo) will help little, and doubling DRAM bandwidth is the lever.
- Reference dual-channel Krackan, 4B: 15.9 tok/s (v0.9.38) x 1.24 (the v1.0.15 decode gain measured on Strix Halo, assumed to transfer) ~ 19.7 tok/s [EST]. That coincides with Strix Halo's 18.8 and with the "NPU cap ~60 GB/s" (3.2 GB x 19 = 61 GB/s) [EST].
- Predicted gain from a second identical stick: from 13.2 toward ~19 tok/s = +44% at the upper end; real-world factors (AC vs battery difference already inside the 13.2, DDR5 2-DIMM timing, the NPU not reaching 60 GB/s: #629 shows only ~23 GB/s on a faulty machine) argue for a central +30-40% (13.2 -> ~17-18.5 tok/s), range +15% to +45%. [EST]
- Gemma4-E2B (ft): 4.0 s/req now. If its decode is also DDR-bound the same multiplier applies to the decode share. Request time split is not given; assuming decode = 65% of 4.0 s, a +35% decode speed-up gives 4.0 - 2.6 x (1 - 1/1.35) = 3.33 s [EST].

LPDDR5X: not an option for this laptop (soldered), but for a future purchase LPDDR5X-7500/8000 on 128 bit = 120-128 GB/s peak, i.e. 1.35-1.4x DDR5-5600 dual; per the Strix Halo result, the extra bandwidth probably does not translate into decode speed once ~60 GB/s is available (see above). So DDR5-5600 dual channel is the sweet spot; don't pay for >5600.

#### What to buy (second stick)
- Buy ONE SODIMM identical to the installed one: same capacity (16 GB), DDR5-5600 JEDEC, same rank/density/manufacturer if possible. Check the installed stick: `sudo dmidecode -t memory | grep -E 'Locator|Size|Speed|Configured|Manufacturer|Part|Rank'`; an empty second slot shows "No Module Installed". If the laptop has only one slot, there is no upgrade path; I could not identify the laptop model (UNVERIFIED).
- Do not buy 6400 XMP SODIMMs: platform tops out at 5600 and laptop BIOSes rarely expose memory settings; a faster kit just downclocks. 5200 sticks would drag both to the slower speed.
- Mismatched capacities (e.g. 16 + 32) run dual-channel only over the lowest-capacity portion (flex-mode style) per a TechPowerUp forum snippet [UNVERIFIED]; don't rely on it.
- Verify after install: `sudo dmidecode -t memory | grep -E 'Configured Memory Speed'` (expect 5600 for both) and a bandwidth test: `sysbench memory --memory-block-size=1M --memory-total-size=64G --memory-oper=read --threads=8 run` (host-side ~44 -> ~85 GB/s is the sanity check; #629 got 86 GB/s on a dual-channel Krackan).
- Side benefit: 32 GB total removes memory-pressure/swap effects (section 6).

---

### 2. Power mode / DPM: what the driver actually does, and can we set it bypassing FLM?

#### Driver mechanics [CODE: /tmp/claude-0/src/xdna-driver/drivers/accel/amdxdna/]
- UAPI: `enum amdxdna_power_mode_type {DEFAULT, LOW, MEDIUM, HIGH, TURBO}` (include/uapi/drm/amdxdna_accel.h:499-505); `DRM_AMDXDNA_SET_POWER_MODE` / `GET_POWER_MODE` (lines 558, 1040, 1136-1141).
- `aie2_pm_set_mode()` (aie2_pm.c:87-145): TURBO = max DPM + clock gating OFF; HIGH = max DPM, gating on; DEFAULT = `dft_dpm_level` chosen by solver; LOW = DPM 0; MEDIUM = max/2. If the DPM goes up, ioctl sleeps 3500 ms (`AIE2_DPM_SETTLE_DELAY_MS`) so the caller does not run during the ramp.
- Solver default (aie2_solver.c:113-153): no QoS params -> `level = max_dpm_level`; LOW-priority (idle) clients -> level 0; device runs at the highest level requested by any active client. `aie2_xrs_set_dft_dpm_level` ignores solver DPM when `pw_mode != DEFAULT` (aie2_pci.c:297-309). So with default mode and an active FLM context the NPU should already run at max DPM.
- Boot: "Boot at the lowest DPM level. The first context raises it." (aie2_pm.c:73-75).
- DPM table, used by npu4/5/6 (Krackan = PCI 17f0 rev 0x20 = npu6, `.dpm_clk_tbl = npu4_dpm_clk_table`, npu6_regs.c:68; id map amdxdna_pci_drv.c:109-111): {npuclk, hclk} MHz = {396,792} {600,1056} {792,1152} {975,1267} {975,1267} {1056,1408} {1152,1584} {1267,1800} (npu4_regs.c:80-89). Max level = 7 (NPU 1267 MHz, H-clock 1800 MHz). Medium = level 3 (975/1267): ~0.70x of the H-clock.
- Permissions: `DRM_IOCTL_DEF_DRV(AMDXDNA_SET_STATE, ..., DRM_ROOT_ONLY)` (amdxdna_drm.c:306): root required, device-global effect.
- Persistence: `ndev->pw_mode` is only reset in `aie2_pm_start()` on first init (aie2_pm.c:80); suspend/resume keep it (aie2_pm.c:44-57). So it lasts until the module is reloaded or reboot.
- Is the mode ioctl what `xrt-smi configure --pmode` calls? The shim's device.cpp:974-995 implements get/set via `DRM_AMDXDNA_{GET,SET}_POWER_MODE` [CODE: /tmp/claude-0/src/xdna-driver/src/shim/device.cpp]. The xrt-smi name -> enum mapping (powersaver=LOW, balanced=MEDIUM, performance=HIGH, turbo=TURBO, default=DEFAULT) is from my memory of XRT, the XRT tree isn't in the clone [UNVERIFIED].

#### Commands
```
## as root, once at boot, before lemond (BDF from `lspci -d 1022:17f0` or `xrt-smi examine`)
sudo xrt-smi configure -d <BDF> --pmode turbo      # blocks ~3.5 s (settle)
sudo xrt-smi examine -r platform -d <BDF>           # prints "Power Mode"; (#514 reports it may still print "performance")
## direct ioctl alternative: a 20-line C/python program that opens /dev/accel/accel0 as root and issues
## DRM_IOCTL_AMDXDNA_SET_STATE { param=DRM_AMDXDNA_SET_POWER_MODE, buffer=&{power_mode=4}, buffer_size=... }
```
Systemd unit sketch (user-space, root):
```
## /etc/systemd/system/npu-pmode.service
[Unit] Before=lemonade-server.service  After=multi-user.target
[Service] Type=oneshot RemainAfterExit=yes
ExecStart=/usr/bin/xrt-smi configure --pmode turbo
ExecStartPre=/bin/sh -c 'echo on > /sys/bus/pci/devices/0000:XX:00.1/power/control'
```
- Unverified caveats: issue #514 says `xrt-smi examine` kept showing "performance" after `--pmode turbo`, though the reporter and a maintainer both observed a small speed change [ISSUE https://github.com/ROCm/FastFlowLM/issues/514]. The driver there may have been the in-tree one; the in-tree 7.3 `aie2_pm.c` may differ from this out-of-tree main (the clone is out-of-tree `amd/xdna-driver` main, 2026-12-18). Confirm with `GET_POWER_MODE`.
- Expected gain: turbo +0-8% decode (see headline 2). On this DDR-bound laptop [EST] the gain is at the low end (0-3%), cost ~+4 W on battery. Rank low. Powersaver/balanced is the opposite lever: do NOT use on battery if latency matters; `balanced` would cut H-clock to 1267/1800 = 0.70x; if a model is compute/dispatch bound, that costs up to -30%, if DDR-bound it costs little. That makes `balanced` a plausible battery-saver experiment: measure decode at each mode with `flm bench`.

#### AC vs battery
- The driver does not read AC state [CODE: no power_supply use in aie2_pm.c / amdxdna_pm.c]. NPU clock is a DPM *cap*; actual NPU clock is then governed by PMFW. Sensors come from `amd_pmf_get_npu_data()` (npuclk_freq, mpnpuclk_freq, npu_busy[], npu_power) via the AMD PMF driver [CODE: amdxdna_sensors.c:8-40] and hwmon labels `NPU_power`/`NPU_temperature` (amdxdna_sensors.c:~160-225). So you can observe the real NPU clock on battery vs AC. Whether PMFW lowers NPU/FCLK on DC is not documented in anything I could read [UNVERIFIED]. The user's 13.2 tok/s on battery is already near the single-channel ceiling, which suggests AC would give only a small gain on that config; verify.
- Commands to test (run `flm bench qwen3.5:4b` or a fixed request loop in each state):
```
powerprofilesctl get; cat /sys/firmware/acpi/platform_profile
cat /sys/class/power_supply/AC*/online
grep . /sys/devices/system/cpu/cpu0/cpufreq/{scaling_driver,scaling_governor,energy_performance_preference}
for h in /sys/class/hwmon/hwmon*; do grep -l NPU_power $h/power1_label 2>/dev/null && cat $h/power1_input; done   # microwatts
sudo xrt-smi examine -r platform   # reports NPU clocks/mode (report names may differ; check `xrt-smi examine --help`)
```
- Test matrix (decide with data): {AC, battery} x {platform_profile power-saver, balanced, performance}; hold NPU mode fixed. If battery=AC within ~3%, the battery handicap is not the issue.

---

### 3. Firmware / driver / kernel versions and performance

- Krackan (17f0 rev 0x20, npu6) uses firmware `amdnpu/17f0_10/` family (npu6_regs.c:66 `.fw_path "amdnpu/17f0_10/"`); latest manifest entry `1.7_npu.sbin.1.1.2.64` and `17f0_20/npu.dev.sbin -> ../17f0_10/1.7_npu.sbin.1.1.2.64` [CODE: /tmp/claude-0/src/xdna-driver/tools/WHENCE]. Issues #625/#629/#1548 all run fw 1.1.2.64 (protocol 7, file `npu_7.sbin`). FLM docs: stock 6.19 in-tree driver cannot load 1.1 fw; use kernel 7.0+ or DKMS; `modinfo amdxdna` should resolve under `updates/dkms` if DKMS [DOC: install_lin.md:51-60, 154, 172; linux-getting-started.md:90-124].
- FW feature gates by version for npu4/5/6: preempt/temporal-only >=6.12, NPU command >=6.15, app health/host buffer >=6.18, FW log/trace >=6.19, calibrate-clock + set-context-priority >=6.24, everything for major 7 [CODE: npu4_regs.c:96-108]. Firmware major 7 gets all features.
- Reported regressions/fixes (all in amd/xdna-driver):
  - #1306: gemm throughput 51.0 -> 21.3 TOPS right after PMF integration; not a real regression but a clock-settle issue; fixed by waiting for settle [ISSUE https://github.com/amd/xdna-driver/issues/1306].
  - #584 "NPU performance drop after commit 3612bc5" (2025-06) [title only, not read].
  - #1805: SMU `cmd 6` (SET_HCLK_FREQ) timeouts on runtime-resume DPM changes; fixed on main by waiting for SMU idle (`aie_smu_exec()`); H-clock changes on every suspend/resume, so avoid frequent resume (`power/control=on`) [ISSUE https://github.com/amd/xdna-driver/issues/1805]. Maintainers say any SMU error requires reboot.
  - Context scheduling: firmware time quantum is 30 ms, now `time_quantum_us` module parameter (read-only, default 30000) [CODE: commit a1eea05, 2026-11-30, aie2_pci.c]. Per-context starvation boost to realtime priority [CODE: commit f2f96cf, 2026-10-23]. "Require CAP_SYS_NICE for real-time hardware contexts" [CODE: commit f49f4a1, 2026-12-14]. If two NPU clients (e.g. FLM LLM + a second FLM model for ASR/embedding, or Whisper) are active, each gets 30 ms slices: avoid concurrent NPU clients during an agent request. #1605: NPU command timeout when the iGPU is concurrently active via ROCm (Strix Halo) [ISSUE title].
- In-tree kernel history I could read (torvalds/linux path log via GitHub, Aug-Nov 2026): HMM/userptr fixes, preallocated hw-context schedulers (Sep 24), fdinfo busy time (Oct 14), AIE2 revision 9 (Sep 29). No DPM/clock-performance commit appears in that window, i.e. 7.2->7.3 in-tree changes are correctness/robustness, not speed [https://github.com/torvalds/linux/commits/master/drivers/accel/amdxdna]. I could not read 6.14->7.1 history (page showed only ~40 commits). The "kernel 6.14 -> 7.3 performance changes" question remains partly [UNVERIFIED].
- Check which module you run: `modinfo -F filename amdxdna; modinfo -F version amdxdna; sudo dmesg | grep -i -E 'amdxdna|firmware'` (modinfo not installed in this sandbox; run on laptop).

---

### 4. Runtime suspend, first-token / cold-start latency

- Idle >5 s: device runtime-suspends (aie2_hw_suspend -> aie2_hw_stop, with hwctx suspend), next job triggers `amdxdna_pm_resume_get()` -> `aie2_hw_resume()` -> `aie2_hw_start()` (PSP firmware start + SMU init + mgmt channel + `aie2_mgmt_fw_init/query` + hw-context restart), then DPM re-set; clock then ramps (3.5 s figure from the driver; 2.4x slow first run in #1306) [CODE + ISSUE].
- In #1805 data on a Hawk Point part: with autosuspend_delay 1 ms, 41,652 suspend/resume cycles, median call latency rose from ~1.1 s to 11.9 s (i.e. a worst case of ~10 s extra per cycle there, an XDNA1 machine with an unrelated bug); `power/control=on` produced 0 resumes and no errors [ISSUE]. Exact resume latency on Krackan is not published [UNVERIFIED]; measure it (below).
- Levers:
  1. `echo on | sudo tee /sys/bus/pci/devices/0000:XX:00.1/power/control` (pm_runtime_forbid). Keeps firmware loaded and clock state; cost = NPU idle power on battery (my guess 100-300 mW, [EST], measure with `NPU_power` hwmon / `powertop`).
  2. Compromise: `echo 600000 | sudo tee .../power/autosuspend_delay_ms` (10 min), plus `echo auto > power/control`. The delay is a standard runtime-PM attribute; thinmintdev used 1800000 ms on Strix Halo [ISSUE #1805].
  3. Keep FLM warm: Lemonade keeps the model loaded; the NPU contexts remain allocated, but only suspended, so (1) or (2) is what removes the resume. Also send a 1-token dummy request when the user starts typing/wakes the assistant [EST], hiding resume + clock ramp behind the user's typing.
- Measure cold vs warm: `curl -s localhost:13305/v1/chat/completions -d '{"model":"...","messages":[{"role":"user","content":"hi"}],"max_tokens":1}' -w '%{time_total}\n'` after 1 s idle vs after 30 s idle; plus `cat /sys/bus/pci/devices/0000:XX:00.1/power/runtime_status`; `sudo dmesg -w | grep amdxdna`.
- Expected gain: eliminates [EST] 0.3-1.5 s on first request after idle (resume) and removes a possible half-speed period at the start of the request; no effect on steady-state tok/s. Works today yes, effort minimal (one sysfs write via udev rule or systemd unit), risk: none for accuracy; battery cost small.

---

### 5. Host-side CPU levers (governor, EPP, cores, priorities)

Evidence that the host matters: #636 (Windows) measured ~60 ms/token CPU dispatch vs ~5 ms NPU compute, ~3064 XRT calls/token (author withdrew causal claims, hook overhead) [ISSUE]; #629 hypothesizes ~1 ms/layer/token fixed host cost; #625 comment shows xrt-smi validate throughput (a host-round-trip test) 46K vs 77K op/s correlating with FLM speed [ISSUE]. FLM source has no spin/affinity/priority code (grep for sched_setaffinity/setpriority/SCHED_FIFO/mlock: none; only the memlock check at src/src/main.cpp:232-258) [CODE]. FLM wrapper: /tmp/claude-0/src/FastFlowLM/src/flm-wrapper.sh.in.

Diagnostic first (decide if host-bound): during decode, `top -H -p $(pgrep -f flm-real)` and `pidstat -t -p <pid> 1`: a thread at ~100% of a core during decode = host/dispatch bound; <30% = NPU/DRAM bound. `perf stat -e task-clock,context-switches -p <pid> -- sleep 10` too. If host-bound, a decode of 13.2 tok/s = 75.8 ms/token: if 25% is host dispatch (19 ms), +30% CPU clock saves ~4.4 ms = +6% tok/s [EST].

Levers (expected gain are [EST], contingent on the diagnostic):
1. EPP / governor: on battery, power-profiles-daemon "power-saver" sets EPP `power` and platform_profile low-power; `balanced` -> `balance_performance`. Set `performance` while the assistant is active: `powerprofilesctl set performance` or `echo performance | sudo tee /sys/devices/system/cpu/cpu*/cpufreq/energy_performance_preference` (needs `amd-pstate-epp` active: `cat /sys/devices/system/cpu/amd_pstate/status`; expected "active"). Expect 0-10% decode if host-bound, ~0 if not; battery cost higher. Measure with `turbostat --quiet --show Core,CPU,Avg_MHz,Busy%,Bzy_MHz,PkgWatt --interval 1` during a request.
2. Prefer a full-speed core for the dispatch thread. Ryzen AI 5 340 is 6 cores; I believe 3x Zen5 + 3x Zen5c, with lower max clock on the "c" cores [UNVERIFIED, recall, not confirmed in a source I could read]. Identify with `cat /sys/devices/system/cpu/cpu*/cpufreq/cpuinfo_max_freq` and `.../amd_pstate_prefcore_ranking`; pin via `CPUAffinity=` in the unit, or `taskset -c <fast cores> -p`. Gain [EST] 0-10% if host-bound. Cheap.
3. Process priority: `Nice=-5` or `CPUWeight=500` for lemond/flm and `CPUWeight=50` for browser/tracker slices (systemd). Helps only under CPU contention; GNOME shell + browser compositing can contend (sub-5% typical).
4. SMT: no evidence; with 6 cores/12 threads a single dispatch thread is unaffected unless the sibling is busy. Skip, or set `isolcpus`-style affinity so the dispatch core's sibling is idle. Low value.
5. `amd_pstate=active` vs `passive`/`guided` and `min_perf`: `scaling_min_freq`/`amd_pstate_lowest_nonlinear_freq`: raising min_perf (`echo <MHz>000 | sudo tee .../scaling_min_freq`) reduces ramp latency for the bursty dispatch thread. DF/FCLK/UCLK p-states are not exposed to Linux userspace on mobile; whether the SoC drops FCLK/UCLK on DC power-saver profile is not documented in anything I read [UNVERIFIED]. The test is: compare memory bandwidth (`sysbench memory read`) and decode on AC/performance vs battery/power-saver.
6. systemd unit tweaks for lemond/flm (verify names): `LimitMEMLOCK=infinity`, `Nice=-5`, `CPUWeight=500`, `IOWeight=500`, `OOMScoreAdjust=-500`, `MemoryLow=6G` (protect model pages), `Restart=on-failure`. memlock must be unlimited or FLM exits with an error [DOC: core-setup-linux.md:162-169, src/src/main.cpp:234-258].
7. GNOME animation/tracker: Disabling animations (`gsettings set org.gnome.desktop.interface enable-animations false`) and tracker-miners (`systemctl --user mask tracker-miner-fs-3`) reduces iGPU/CPU/DRAM background load; effect on NPU decode is [EST] <2% unless the machine is already DDR-saturated (it is, single channel), in which case every competing GB/s counts: iGPU scanout alone at 1080p60 is ~0.5 GB/s, a hardware-accelerated browser video can add several GB/s [EST]. Measure with a browser playing video during decode.

---

### 6. Memory management: THP, IOMMU/SVA, zram/swap, pinning, CMA, NUMA

How the driver gets host memory [CODE]: default mode binds the process address space to the NPU with IOMMU SVA/PASID (`iommu_sva_bind_device`, amdxdna_drm.c:61-131); there is no IOVA mapping unless module param `force_iova=1` (amdxdna_iommu.c:19-21, 200-216). BOs are shmem-backed (`drm_gem_shmem`, amdxdna_gem.c:11, 1165-1202); user buffers use HMM faulting (`hmm_range_fault`, amdxdna_gem.c:1816-1946) and, for ubuf imports, `pin_user_pages` (amdxdna_ubuf.c:237). CMA/carveout BOs are `dma_alloc_coherent` (amdxdna_gem.c:1660); debugfs `carveout` knob exists (amdxdna_debugfs.c:238).

- **THP**: #1817 says on Linux the NPU gets 2 MB translations for buffers on transparent huge pages and 4 KB pages cap NPU DMA at ~70-80 M translations/s on Windows; Linux microbenchmark with 2 MB pages hit 89.6 GB/s on 256 B-row gather vs 15.6 GB/s at 4 KB on Windows [ISSUE]. Caveat from the same thread: forcing 2 MB-backed buffers on Windows made no difference in prefill, and the NPU's own page-table leaf may be 4 KB regardless. Fedora's default `transparent_hugepage=madvise`, so XRT/shmem buffers likely use 4 KB pages unless FLM/XRT madvise (not observed in FLM source). Try: `echo always | sudo tee /sys/kernel/mm/transparent_hugepage/enabled` and `echo within_size | sudo tee /sys/kernel/mm/transparent_hugepage/shmem_enabled` (shmem THP is what `drm_gem_shmem` BOs would use, [UNVERIFIED which kernel releases honor it for DRM shmem objects]); check usage `grep -E 'AnonHugePages|ShmemHugePages' /proc/meminfo` and per-process `grep AnonHugePages /proc/<flm pid>/smaps_rollup` during a request. Expected gain [EST]: decode 0-3% (long sequential weight streams do not hit the translation limit), prefill 0-10%. Risk: memory bloat/latency spikes with `always` (use `madvise` first + shmem only). Works today yes; unmeasured.
- **IOMMU**: `amd_iommu=off` is not viable (default SVA path needs the IOMMU; no fallback unless `force_iova`, which also needs an IOMMU group) [CODE]. `iommu.passthrough=1` (`iommu=pt`) was already in the cmdline of the #629 machine, which still ran at 50% [ISSUE], and #1817 saw the same 2 MB/4 KB rates with driver-built mappings vs process page tables on Strix Halo. So expect <3% from IOMMU settings; leave default. If you want to test: `modprobe amdxdna force_iova=1` (param mode 0600).
- **ATS/PRI**: no knob in the driver; skip.
- **Swap/zram**: SVA/HMM buffers are faulted pages; under pressure the kernel can reclaim/migrate them, the MMU notifier invalidates, and the NPU job stalls on the next access (driver has `hmm_range_fault` timeout handling, commit d382dec 2026-12-17, and wait on job fences in notifier, d0e88bc 2026-12-15) [CODE]. FLM footprint with a 4B model is 3.2 GB plus KV; but #636/#720 report "inference 27 GB" virtual/resident figures for 2B-9B models (cause unestablished) [ISSUE]. On 16 GB with browser + IDE + several loaded Lemonade models, swapping is plausible. Levers: `sysctl vm.swappiness=10`, don't load several FLM models at once, `MemoryLow=` on the lemond slice, zram is fine as a last resort but compressed swap-ins of NPU pages are slow ([CODE] `amdxdna_gem.c:1846-1855` mentions pages "decompressed on swap-in" requiring cache flush). Check pressure: `cat /proc/pressure/memory; vmstat 1; grep -E 'SwapCached|Swap' /proc/meminfo; smem -P flm`. A second 16 GB stick fixes this too.
- **Hugepages (hugetlbfs)/mlock/NUMA**: single NUMA node on APUs, nothing to gain; `LimitMEMLOCK=infinity` is a requirement not a speed lever. `vm.watermark_boost_factor=0` was used by one user to reduce NPU resume failures [ISSUE #1805]; harmless to try.

---

### 7. Ranked levers for THIS laptop (Qwen3.5-4B 13.2 tok/s decode; Gemma ft 4.0 s/req)

| # | Lever | Expected gain (math/label) | Accuracy risk | Effort | Works today |
|---|---|---|---|---|---|
| 1 | Second identical DDR5-5600 SODIMM (dual channel), if laptop has a 2nd slot | decode 13.2 -> ~17-18.5 tok/s (+30-40%, range +15..+45%) [EST: 38 GB/s used of 44.8 peak; reference dual-ch Krackan ~19.7 est.] ; also removes swap risk | none | buy+5 min | yes if slot exists (unverified) |
| 2 | Keep NPU out of runtime suspend (`power/control=on` or autosuspend >=10 min) + warm-up ping | removes ~0.3-1.5 s [EST] from first request after >5 s idle, avoids half-speed clock ramp (21.3 vs 51 TOPS measured, #1306); 0% steady-state | none | 1 line / udev rule | yes |
| 3 | Check AC-vs-battery, platform_profile and EPP effect (measure only; then pin `performance` EPP and a fast core for the dispatch thread if host-bound) | 0-10% decode if host-bound [EST]; ~0 if DDR-bound | none | 30 min measurement | yes |
| 4 | `xrt-smi configure --pmode turbo` at boot (root oneshot), since FLM skips it on Linux | +0-3% (DDR-bound) up to +8% (#514 +0.1%/+3%; #629 +7.7%), cost ~+4 W | none | 10 lines systemd | yes, but #514 says status may still read "performance" |
| 5 | THP always/shmem within_size | decode 0-3%, prefill 0-10% [EST], unmeasured; may be 0 | none | sysfs write | yes, unverified |
| 6 | Fewer competing memory consumers (iGPU compositor/browser video, GNOME animations/tracker) on a single-channel DDR-bound box | 1-5% [EST]; larger if browser plays video | none | low | yes |
| 7 | Avoid concurrent NPU clients (30 ms quantum time slicing) and concurrent iGPU ROCm compute (#1605 NPU timeouts) | avoids up-to-2x slowdown when two clients are active [EST] | none | policy | yes |
| 8 | Memory pressure hygiene (swappiness, MemoryLow, one model loaded) | 0% unless swapping; avoids multi-second stalls | none | low | yes |
| 9 | systemd Nice/CPUWeight/CPUAffinity for lemond/flm | 0-3% | none | low | yes |
| 10 | LPDDR5X (soldered) future machine | not worth chasing: Strix Halo with 2-3x bandwidth only gets 18.8 tok/s on 4B (published) | n/a | n/a | n/a |

Not worth doing: `amd_iommu=off` (breaks SVA path), `powersaver`/`balanced` pmode on battery for latency, SMT off.

### 8. Exact measurement procedure (A/B protocol, 10 min each)
```
## 0. baseline facts
sudo dmidecode -t memory | grep -E 'Locator|Size|Speed|Part'
lspci -nn | grep -i -E '17f0|neural|npu'          # get BDF
cat /sys/bus/pci/devices/0000:XX:00.1/power/{control,runtime_status,autosuspend_delay_ms}
uname -r; sudo dmesg | grep -i amdxdna | head; xrt-smi examine
## 1. NPU health (host latency): expect >=75K op/s throughput on Krackan (#625: 77K good, 46K = the slow machine)
sudo xrt-smi validate -d XX:00.1                    # compare TOPS=51 and 'throughput' line, run twice (first run after resume may be low)
## 2. fixed benchmark (same model, same ctx), 3 runs each
flm bench qwen3.5:4b -c 4096   # or a fixed curl loop through lemonade with max_tokens=64, temperature 0
## 3. while it runs, in other shells
sudo turbostat --quiet --show Core,CPU,Avg_MHz,Busy%,Bzy_MHz,PkgWatt --interval 1
top -H -p $(pgrep -f flm-real)
watch -n1 'cat /sys/class/hwmon/hwmon*/power1_input /sys/class/power_supply/BAT*/power_now 2>/dev/null'
sudo sysbench memory --memory-block-size=1M --memory-total-size=32G --memory-oper=read --threads=8 run
## 4. change ONE variable per run: AC/battery, platform_profile, EPP, pmode, power/control, THP
```
Report tok/s, TTFT cold (after 30 s idle) and warm, turbostat Bzy_MHz, and NPU power.

---

### 9. Could not verify / open items
- Phoronix Krackan memory/Linux articles, AMD product page, kernel.org amdnpu docs, arXiv 2602.06063 (DATE 2026 NPU decode paper), FLM how-it-works page: blocked by sandbox network policy; used only search snippets, tagged UNVERIFIED.
- No reported single-vs-dual-channel FLM A/B exists in anything I could read; all dual-channel inference is by comparison across machines (math in section 1).
- Exact mapping `xrt-smi --pmode` names to driver enum, and whether the in-tree 7.3 driver has the same `aie2_pm.c` behaviour as the out-of-tree main: not confirmed.
- Zen5/Zen5c core split of Ryzen AI 5 340: from recall only.
- Whether PMFW lowers NPU clock/FCLK on DC: not documented in anything read.
- Why #629's Krackan mini-PC is half speed: unresolved upstream (open, no maintainer reply).


---

## F. Quantization, per-token bytes, LM-head / vocab trimming, layer/width pruning

Scope: what a decoded token costs in bytes on the NPU (FLM v1.0.17 main, cd13ae3), how big the lm_head share is, and which levers cut it.
Network note: huggingface.co and sebastianraschka.com are NOT reachable from this sandbox, so Qwen3.5-4B / Gemma 4 E2B HF `config.json` could not be fetched. Dimensions are taken from FLM source constants where possible and flagged otherwise.

### 1. Key facts found in FLM source (verified)

| Fact | Evidence |
|---|---|
| Qwen3.5-4B: D=2560, vocab=248320 (tied embedding), 32 layers, 5 aux layers for DFlash | `flm-dev-kit/FLM_DLL/detail/qwen3_5vl_npu/speculate/dflash2_draft.hpp:22-23`; `qwen3_5vl_speculate_impl.hpp` ("not the 4B target": D!=2560, VOCAB, `num_hidden_layers != 32`) |
| Qwen3.5-4B lm_head is stored **Q8_0** in model.q4nx (`default_tensor_type: Q8_0`) and **re-quantized to Q4_K at load time** (4.625 bit/weight) if `lm_head_q4k.xclbin` exists in the model's xclbin folder. Env `QWEN35_LMHEAD_Q8=1` forces Q8 (8.5 bit). Comment: "decode's lm_head is bandwidth bound". | `flm-dev-kit/FLM_Q4NX_Converter/configs/qwen3.5_4b.json:124-128`; `FLM_DLL/detail/qwen3_5vl_npu/qwen3_5vl_npu.cpp:66-82,182-197`; `lm_head_q4k.hpp` header; `FLM_DLL/include/weight_desc.hpp:94` (4736 B per 32x256 chunk = 4.625 bit) |
| Body weights: `default_tensor_type: Q4_K` (same 4.625 bit/w layout, bf16 S/M per super-block + uint8 group scale/min); norms/q_norm/k_norm BF16. Model repo branch is named `flm_q4k_high_precision`. Activations are bf16 end to end (x never re-quantized). | `configs/qwen3.5_4b.json:12`; `quant.md` (Q4_K section); `src/model_list.json` qwen3.5 4b url `.../resolve/flm_q4k_high_precision` |
| lm_head loop count is purely `vocab_size_padded/1024` rounds, each round = 8 columns x 4 cores x 32 rows; **the whole matrix is streamed every token, no top-k / partial / early-exit; logits written as bf16 [vocab_padded] and synced to host (~0.5 MB), sampling is on CPU.** `assert(VOCAB_SIZE % 1024 == 0)`; vocab_size read from the package `config.json`. | `qwen3_5vl_npu_sequence.cpp:804-880` (`gen_lm_head_seq`); `qwen3_5vl_model_def.hpp:166-167`; `qwen3_5vl_npu.cpp:129-130,356` |
| Decode window per token = `layer_then_lm` -> lm_head -> `lm_then_layer` control-packet switches. Without the switches file (and always with preemption on, or on HRX backend: "Not covered: HRX") lm_head runs in its own hardware context: **about 2.7 ms per context switch, two per token = ~5.4 ms of the ~75.8 ms/token at 13.2 tok/s (7%)**. Need to check which backend Lemonade/FLM uses on this Linux box. | `FLM_Xclbin/Qwen3_5/decode_switches/README.md` lines 11-16, 36 |
| `DECPROF` env-less stderr print exists in the decode path (embed / layers / xsync+lmstart / lm_wait / logits_sync per token, in us) -> gives the real lm_head share on our machine for free. | `qwen3_5vl_npu.cpp:359` |
| DFlash2 for Qwen3.5-4B ALREADY uses an FR-Spec-style pruned drafter head: `draft_vocab.txt` (sorted unique ids, multiple of 32; the "64k list", Q4_K rows taken from the Q8_0 lm_head). Verification uses the full head (`verify/lm8.cpp`, 8 rows per pass). | `qwen3_5vl_speculate_impl.hpp:160-215`; `speculate/dflash2_draft.cpp:296-297`; `tools/dflash2_run.cpp:59-72`; `src/model_list.json:422,1290` |
| Token embedding is a **row gather** (embedding_q8_0, loaded from the tied lm_head when no separate embed): 1 row/token -> embedding table size costs RAM, not bandwidth. | `qwen3_5vl_npu.cpp:134-163`; `embedding_q8_0.hpp:77` |
| Gemma 4 E2B (gemma4e_npu): lm_head dtype `flm_q41` (4-bit + bf16 scale + zp/bias ~5 bit/w), body default `Q4_1`; per-layer embeddings (`model.per_layer_token_embd.weight`) are a lookup table, only `per_layer_model_proj`/`per_layer_projection` (BF16 for proj in config) are streamed. vocab padded to 1024. | `gemma4e_npu_def.hpp:120,254,288`; `configs/gemma4.json:16-35,67-71,123-126`; `src/detail/lm_head/lm_head.cpp` (older generic head: `chunk*hidden*5/8` bytes = 5 bit/w, 4 split apps) |
| Quant formats in tree: Q4_0/Q4_1 (older, generic), Q4_K (4.625 b, Qwen3.5/3.8/4), Q8_0 (8.5 b, lm_head, some small models), Q1_0 (Bonsai 1-bit, `q4nx/q1_npu.py`), Q4_G32/G128 only for the "core" (dev04, other-silicon) entries. No sub-4-bit mixed format (e.g. Q3/Q2) for aie2p besides Bonsai 1-bit. | `FLM_Q4NX_Converter/README.md` "Supported Models"; `model_list.json` keys `bonsai`, `*-core` |
| FLM already has host-side constrained decoding (xgrammar `FillNextTokenBitmask`, `accept_forced`), but **no jump-forward / forced-token batching and no sparse lm_head**: NPU still computes all 248k logits, CPU masks them. | `src/common/chat/chat_grammar.cpp:1290,1304`; `src/common/AutoModel/automodel.cpp:1140`; grep for jump/FindJumpForward = none |
| `skip_next_logits()` hint exists on the backend API (consumed by OGA engine; not implemented in NPU engines I checked) -> NPU engines always run lm_head even for prefill chunks' last token unless skipped via `PREFPROF` path. | `src/include/AutoModel/model_backend.hpp:138-141` |

### 2. Bytes per decoded token (MY ESTIMATE, math shown)

Qwen3.5-4B (D=2560, V=248320, 32 layers = 24 Gated-DeltaNet + 8 gated full-attention if 3:1 pattern holds [unverified]; n_kv=4 x head_dim 256 [my recollection, unverified]).

- lm_head Q4_K: 248320 x 2560 x 4.625/8 = **367.5 MB** (padded 248832 rows: 369 MB). FLM comment says "~350 MB". lm_head Q8_0 would be 675 MB.
- Body (non-embedding params ~3.4B [my estimate = 4B total minus 0.64B embed, vision excluded]) x 4.625/8 = ~1.9-2.1 GB (some tensors BF16/Q8 in "high_precision" branch -> upper end).
- KV (full-attn layers only): 8 layers x 2 x 4 x 256 x 2 B = 32 KB/token -> ctx 2k: 65 MB, ctx 9k: 295 MB. GDN recurrent state ~24 layers x ~1-2 MB (read+write) ~ 25-50 MB, ctx independent. Total KV/state ~ 60 MB @2k, ~330 MB @9k.
- Embedding: 1 row x 2560 x ~1 B = 2.6 KB. Negligible.
- Total ~2.3-2.6 GB @2k, ~2.6-2.9 GB @9k. At 13.2 tok/s that is 31-37 GB/s effective = 70-80% of 44.8 GB/s peak: consistent with a bandwidth-bound decode (sanity check passes; supports the model tok/s ∝ 1/bytes). The 5.4 ms of context switching (if applicable) is a fixed term, not shrinking with vocab.
- **lm_head share of bytes: 13-16% (Q4_K head), 22-26% (if Q8 head).** Real share can be read from DECPROF `lm_wait`.

Gemma 4 E2B (hidden 1536, 35 layers, vocab 262144 - hidden is from my memory, unverified; HF config not reachable): lm_head ~ 262144 x 1536 x 5/8 = **252 MB**; body ~1.9B non-embedding x 5/8 = ~1.2 GB; PLE table (262144 x 35 x 256 params) is gathered, only ~9k values/token. lm_head share ~ 15-17%. Gemma ft being ~1.6-2x faster than Qwen is consistent with ~1.45 GB vs ~2.4 GB per token.

### 3. Speedup table: vocab trimming (tok/s ∝ 1/bytes, calibrated to 13.2 tok/s)

Computed in python (body 1.9-2.1 GB, KV 60-330 MB). Range = body/KV uncertainty.

| Kept vocab | Q4_K head (today) | If head were Q8 |
|---|---|---|
| 100% | 13.2 | 13.2 |
| 52% (~129k) | **14.1-14.3 tok/s (+7-8%)** | 14.7-15.1 (+12-14%) |
| 25% (~62k) | 14.6-15.0 (+11-13%) | 15.8-16.3 |
| 15% (~37k, tool-only) | 14.9-15.3 (+13-16%) | 16.2-16.9 |

Ceiling: removing lm_head entirely = +15-18%. So vocab trimming alone is worth ~+8% to +15%, not a game-changer, because FLM already shrank the head 8.5 -> 4.625 bit. For a ~70 output tokens request that is ~0.4-0.8 s saved of the ~5.3 s decode (at 13.2 tok/s) -> roughly 0.4 s/request at 52%, 0.7 s at 15%. Gemma E2B: 52% kept -> saves 0.48 x 252 MB = 121 MB of ~1.45 GB = 8.3% -> ~1.09x; 15% -> ~1.14x.
Also trimming cuts CPU work (bf16 logits copy 0.5 MB -> 0.26 MB, xgrammar bitmask 248k bits, sampling sort/softmax over 248k) - small (sub-ms) but real. No retraining needed for any of these (lossless for the kept set; renormalizes softmax over the kept set which, for tools, is benign).

#### How to do it (feasible path inside FLM, no kernel rebuild)
1. Corpus frequency count (our eval prompts + tool JSON + Polish/English text, `<tool_call>` etc.), choose set S, **closure under BPE merges** (a kept token's merge-chain parents must be kept, or drop the merges that create dropped tokens) so the tokenizer never emits a dropped id. Keep all special/added tokens used by the chat template (`<|im_start|>`, `<|im_end|>`, `<tool_call>`, `</tool_call>`, `<think>`, `</think>`, tool_response markers, EOS ids from config/generation_config) and byte-fallback 256 tokens (otherwise unknown chars can't be encoded). Renumber ids contiguously 0..N'-1 (kernel rounds over rows, ids >= vocab_size are invalid).
2. Rewrite `tokenizer.json` (model.vocab, merges, added_tokens ids) and `config.json` `vocab_size` (+ eos/bos/pad ids, `mask_token_id` if DFlash); slice the rows of `lm_head.weight` / `model.embed_tokens` in the same order. Tied: the FLM package has **only** `lm_head.weight` (Q8_0 [V/32][D/256] blocks, 32 rows per block) and derives the embedding from it, so slice in whole 32-row blocks and keep N' a multiple of 1024 (padded) - pad with unused rows. Converter hooks: `q4nx/models/qwen35.py:42-60` (tied handling), `convert.py -i gguf` path; easiest is to trim the GGUF/HF safetensors first (llama.cpp gguf-py can write a trimmed GGUF), then run the normal converter. Pitfall: HF tied embeddings -> trimming `embed_tokens` and `lm_head` must stay identical; do not untie.
3. FLM loader: `src/common/tokenizer/tokenizer.cpp:46` reads `added_tokens` from tokenizer.json, so a consistent trimmed tokenizer.json should load; test `test_gemma4_tokenizer`-style round trip. xgrammar builds its TokenizerInfo from the same vocab, so grammar stays consistent. Check `chat_template.jinja`, tool-call parser constants for hard-coded ids (not verified).
4. Disable DFlash2 for the trimmed model (it hard-requires VOCAB==248320, `qwen3_5vl_speculate_impl.hpp`), which we do not use anyway (spec was slower).
5. Accuracy risk: low for tool calls if all JSON/Polish/English tokens kept; **risk = tokenization drift** (rare words encode into more tokens; model never saw non-canonical splits at scale) and dropped rare tokens inside user-supplied text (names, emoji, other scripts) -> byte fallback. Validate on the 386-scenario eval. Doesn't need retraining. For Lemonade: ship as a custom model dir (Lemonade/FLM load by package folder; needs an entry/`flm pull`-style local path - unverified).
Effort: medium (1-2 days incl. eval). Works today: yes (no closed-source change), modulo local-model registration.

### 4. Smarter lm_head levers (ranked by payoff/cost)

A. **Grammar-aware sparse head (CPU shortlist) — exact, big only combined with forced-token batching.** xgrammar already yields the allowed-token bitmask. In constrained positions (JSON braces, key names, enum tool names, known arg keys) the allowed set is tiny (1..~300 tokens). Compute logits only for those rows on CPU: 300 rows x 2560 x ~1 B = 0.77 MB dequant-dot with AVX-512 -> tens of us, versus 367 MB NPU stream. Requires: keeping a CPU copy of the head (Q8 370-675 MB RAM; RAM is only 16 GB, ok) and skipping the NPU lm_head dispatch on those steps (NPU step = layers only, saves ~15% of that step; but note the `lm_then_layer` switch structure would need a layers-only window). Gain ~ +15% on constrained steps (~50-70% of tool-call tokens) -> ~+8-10% overall on call 1. Needs FLM source change (open: qwen3_5vl_npu.cpp is in flm-dev-kit/FLM_DLL, but the Lemonade-shipped build is a release binary, so we'd have to build our own FLM). Exactness: exact when grammar mask is applied anyway (FLM applies it after full logits).
B. **Jump-forward / forced-token batching (overlaps with grammar topic).** When the allowed set is a single token (or a fixed string like `{"name": "`), skip decode entirely and push the forced run through prefill-style batched forward (prefill 920-1340 tok/s vs decode 13.2 => a run of m forced tokens costs ~1 weight pass, not m). FLM has `accept_forced` (automodel.cpp:1140) but no run batching; xgrammar provides FindJumpForwardString. MY ESTIMATE: if ~40-50% of a ~60-token tool call is deterministic scaffold in runs of ~4: passes 60 -> ~35, i.e. up to 1.5-1.7x on call-1 decode, an order bigger than vocab trimming. Exact. Needs FLM change (or a client-side equivalent: send a prefix as assistant-prefill and let model continue; cannot be done via Lemonade without raw completion endpoint — unverified).
C. Two-stage / hierarchical head, candidate-set-and-verify: lossless version = FR-Spec (arXiv 2502.14856): draft with a frequency-pruned head (25% vocab cut LM-head draft cost 75%), verify with full head; avg 1.12x over EAGLE-2 on 128k-vocab Llama-3. FLM's DFlash2 already does this for the drafter (64k ids). For target decoding without a drafter, a "hot-head + fallback" is NOT lossless: a cold token could win and you cannot know without scoring it; a safe bound needs ||h||·max-row-norm of the cold set, too loose. Only safe inside grammar-constrained positions (A). Verdict: don't build a custom approximate head; do static trimming (section 3) + A.
D. Drop the FLM Q4_K re-quantization? No: it is already the speed-optimal choice (8.5 -> 4.625 bit). Going lower for the head (Q3/Q2-ish) is not in the kernel set; head quality matters for rare-token ranking; skip.
E. Verify batched head cost: spec verify of 8 rows reads the head once (`lm8`), so spec amortizes the head too; irrelevant to us.
F. Eliminating the 2 x 2.7 ms context switches (if our backend pays them): ~5.4 ms/token = 7% -> +7.6%. Check `DECPROF` output and whether `qwen3_5_decode.switches` is shipped in `~/.config/flm` xclbins/Qwen3.5-4B-NPU2 and preemption is off (`FLM ignores --pmode on Linux` — in the brief). Run `flm` with the stderr visible to see "decode lm_head shares the layer hardware context" header line (qwen3_5vl_npu.cpp:78). Zero-cost to check. Unverified on our box.

### 5. KV / state quantization
- Search of the FLM tree: KV is bf16 in the xclbin attention kernels; no KV-quant option (not verified exhaustively; no `kv_cache_dtype` knob found in `model_list.json` or Q4NX converter). Only 8 of 32 layers have KV (if 3:1), so even INT8 KV would save 32 KB x ctx/2: at 9k ctx 150 MB of ~2.8 GB = 5%; at 2k ctx 1.2%. Not worth a kernel rebuild. The ctx-dependent cost is rather the 9k-token prefill (7.4k tool-schema tokens, topic of others).
- GDN state is fixed size (not ctx dependent); bf16/fp32 unclear.

### 6. Layer skipping / early exit / width pruning (all need retraining or at least calibration; kernels are shape-fixed)
Per-layer cost ~ (body 2.0 GB)/32 = ~62 MB = 2.6% of per-token bytes (+ its KV/state).
- Depth pruning, drop k layers (ShortGPT/Minitron-style cosine layer-importance): k=4 of 32 -> -12.5% body -> ~1.11x; k=8 -> ~1.23x. Without distillation accuracy collapses quickly for 4B models; with KD Minitron reports width-pruned > depth-pruned on general accuracy, but depth-pruned Llama-3.1-Minitron-4B BFCL (function calling) ~ on par with width (per web summary of arXiv 2408.11796; I could not read the table: **flag as unverified**). Qwen3.5 hybrid: GDN layers hold recurrent state, so removing a GDN layer also shifts the 3:1 pattern the xclbin is built for. FLM's Qwen3.5-4B decode xclbin is `MODEL_TYPE QWEN3_5_4B` with 32 layers hard-coded (dflash2 also asserts 32): **a pruned model needs new xclbin build (sources open under FLM_Xclbin/Qwen3_5/qwen3_5_decoding, needs AIE toolchain)**. Effort: high (weeks), retraining yes, works today: no.
- Width pruning (MLP intermediate -25%): MLP is ~2/3 of body -> -17% bytes -> 1.2x. Same blocker (shapes baked in kernels) + KD needed (Minitron used ~94B tokens for 15B -> 8B; small budgets give visible regressions).
- LayerSkip / early exit / self-speculation (arXiv 2404.16710): needs training with layer dropout + early-exit loss; the shared head would run at each exit (expensive here since head=15% of cost) — poor fit. Not recommended.
- Cheaper alternative with same effect: just use the smaller/faster model (Gemma E2B ft = 349/386 @ 4.0 s already beats Qwen 341/386 @ 6.4 s).

### 7. Other format levers
- Q4_K -> lower bit body (Q3_K-like/Bonsai 1-bit): FLM has Q1_0 kernel only for the Bonsai-8B model (`bonsai_npu`, `q4nx/q1_npu.py`), 1.17 GB for 8B (model_list.json: `size: 1165858585`). Not tool-call tested; a 1-bit 8B at 1.17 GB/token would, on bytes alone, decode ~2x faster than Qwen3.5-4B Q4_K (2.4 GB) — MY ESTIMATE; worth an eval run (`flm run bonsai:8b` if FLM 1.0.17 serves tools: check `tools` key absent in its model_list entry -> **no `"tools": true`**, so Lemonade tool-calling may not be enabled).
- Gemma 4 E2B head Q4_1 -> Q4_K-style re-quant at load (as Qwen does with Q8->Q4K) would only save ~7.5% of the head (5 -> 4.625 bit): trivial.
- bf16 activations: no precision lever left for bandwidth (activations are KBs).

### 8. Ranked levers (this laptop)

| # | Lever | Expected speedup (math) | Accuracy risk | Effort | Works today |
|---|---|---|---|---|---|
| 1 | Jump-forward / forced-token batched passes for tool-call JSON (B) | up to ~1.5-1.7x on call-1 decode (60 -> ~35 passes), est. | none (exact) | high: FLM engine+scheduler change, own FLM build | no (FLM lacks it) |
| 2 | Check/enable decode context-switch file + preemption off (F) | +7% (5.4 of 75.8 ms) if currently paying | none | low (config/verify) | maybe; verify via DECPROF |
| 3 | Vocab trim to ~52% | +7-8% (13.2 -> 14.2) | low; tokenizer drift | medium | yes (custom package) |
| 3b | Vocab trim to 15-25% (tool-only specialized model / Polish-limited) | +11-16% | medium (free-text limited; byte fallback) | medium | yes |
| 4 | Grammar-aware sparse CPU head on constrained steps (A) | ~+8-10% overall | none (exact) | high (own FLM build) | no |
| 5 | Depth/width pruning + KD | 1.1-1.25x | medium-high | very high + new xclbins | no |
| 6 | KV quant | ~1-5% | low | high (kernels) | no |
| 7 | Bonsai-8B 1-bit as third model | up to ~2x bytes advantage (estimate), tool support unverified | unknown/high | low to test | maybe |

Unverified/flagged: HF configs (hidden/heads/intermediate beyond D=2560, V=248320, L=32), Gemma E2B hidden=1536, KV/state sizes, whether our Linux backend uses decode switches, BFCL numbers for Minitron.


---

## G - "Anything else clever": fast paths, caches, cascades, prefill, constrained decoding

Repo: /home/user/panda-assistant @ 53a29fe (0.36.0). FLM tree: /tmp/claude-0/src/FastFlowLM/src (paths below relative to it unless stated). Lemonade: /tmp/claude-0/src/lemonade.

### 0. Baseline model (used for all the math) - MY ESTIMATE, consistent with the measured numbers

Measured (BRIEF): Qwen3.5-4B decode 13.2 tok/s (76 ms/tok), cached TTFT 0.65 s (agent.rs:809-812 comment: "7.5K tokens, 6.4 s once, then 0.65 s"), 60-80 out tok/request, 2.1 calls/request. Gemma-ft assumed ~2x faster decode = ~26 tok/s (38 ms/tok).
- Qwen: 2.1 x 0.65 + 70/13.2 = 1.4 + 5.3 = 6.7 s (measured 6.4). Gemma: 1.4 + 70/26 = 4.1 s (measured 4.0). So the model fits: **every decode token saved is worth 76 ms (Qwen) / 38 ms (Gemma); every model call avoided is worth ~0.65 s + its tokens.**
- Typical single-action call1 = ~25 tok (Qwen Hermes-JSON call incl. `<tool_call>` wrappers) -> Qwen 0.65+1.9 = 2.5 s, Gemma 0.65+1.0 = 1.6 s. Call2 (reply, ~20 tok) -> Qwen 2.2 s, Gemma 1.4 s.

What is ALREADY in the repo (do not re-propose):
- `warm()` agent.rs:813 + service.rs:663: prefix prefill at window open. FLM has an 8-slot / 4 GiB prefix cache by default (common/prefix_slot_cache.cpp:16-17).
- `quick_confirm` agent.rs:1337-1360: one-action English turn ends on the tool's own result string (skips call2, "~2.8 s"). Allow-list `CONFIRMS` core/src/tools/mod.rs:185 (30 tools). **Explicitly disabled for Polish** (agent.rs:1341-1343).
- Reply-as-tool on round 1 (`final_reply_schema` agent.rs:2009, `tool_choice: required`), `ask_smarter_model` hand-off (escalate_schema agent.rs:375), repair.rs, nudge/force_completion.

### 1. Eval-set census (what fraction is "simple")

Computed from core/eval/scenarios.json (180 families -> 386 prompts incl. paraphrases; my script, scratchpad rx.py):

| class | prompts | share |
|---|---|---|
| simple device/slot commands (dark mode, volume N, brightness N, wifi/bt, mute, DND, night light, power mode, media_control, open_app, open_settings, disconnect_*) | 60 | 15.5% |
| other single "confirm" tools needing entity resolution / context (reminders, connect_bluetooth, move_file...) | 76 | 19.7% |
| multi-tool / chain | 69 | 17.9% |
| pure chat / answers / no tool | 45 | 11.7% |
| other tools (search, mail, files, research...) | 136 | 35.2% |

Polish prompts (diacritics/PL keywords heuristic): 143/386 = 37%; of those 53 (13.7% of all) are single CONFIRMS-tool turns that do NOT get quick_confirm today. English single-CONFIRMS turns: 83 (21.5%) already do.

**Caveat**: the eval set is a deliberately varied test set; real voice usage is repetitive and probably more skewed to toggles/media/open-app (my guess 25-40%), not measured.

### 2. Ranked levers

Savings are "per hit" and "mean per request" (mean = hit rate x per-hit saving). Qwen / Gemma-ft.

#### L1. Rule/regex+slot router in front of the LLM (Home Assistant "Assist"-style) - **works today, best ROI**
I wrote a ~25-line regex grammar (fullmatch only; reject if text >60 chars, has "\n", or any conjunction/comma) for 11 intents (volume N, brightness N, dark mode on/off, wifi/bt/night-light/DND on/off, mute/unmute, open <app>, media next/prev/pause/resume, settings panel), EN+PL, and ran it over ALL 386 prompts:
- hits **38 (9.8%)**, correct **35 (92% precision)**, 0 false triggers on the 326 non-simple prompts. The 3 errors: "open spotfy"/"open spotifu" (needs fuzzy match vs installed apps - the app already has app search, core/tests/app_search.rs) and "otwórz terminal" (-> open_terminal, a special case). All fixable -> ~38/386 at ~100% precision.
- Ceiling: 60 simple prompts (15.5%) with an intent classifier; rules miss paraphrases ("make everything dark please", "a bit louder" which needs current volume, "ok turn it back on" which needs chat state). Those must fall through to the LLM.
- Per-hit saving: fast path ~0.15-0.3 s (tool exec + templated reply). English (already quick_confirm, 1 call): saves 2.5-0.2 = **~2.3 s Qwen / ~1.4 s Gemma**. Polish (2 calls today): 4.7-0.2 = **~4.5 s Qwen / ~3.0 s Gemma**.
- Mean per request: eval mix (9.8%, ~63% EN / 37% PL hits => avg ~3.1 s Qwen, ~2.0 s Gemma): **~0.30 s Qwen / ~0.20 s Gemma**. At the 15.5% ceiling ~0.48 / 0.31 s. If real usage is 35% simple: ~1.1 / 0.7 s.
- Accuracy risk: low if strict (full-match + no leftover words + numeric range check + `undo` available); a wrong silent action is the failure mode, so no fuzzy slot guessing; anything unmatched -> LLM. Fallback design: `route(text) -> Option<ToolCall>` run before `Agent::ask`'s first `run_turn`, push the synthetic assistant tool_call + tool result into `self.messages` so follow-ups ("make it louder") keep context.
- Effort: low (1-2 days in Rust, a `fast.rs`; test via an eval variant). Works today yes.

#### L2. kNN / embedding router + semantic cache (generalises L1)
- Embedding on NPU: FLM catalog has Embedding-Gemma-300M-NPU2 (0.61 GB footprint, model_list.json) and EmbeddingGemma-2-740m (1.8 GB). FLM serves `/v1/embeddings` (server/server_routes.cpp:246) and Lemonade starts embed models with `--embed 1` (lemonade/src/cpp/server/backends/fastflowlm/flm_arg_resolver.cpp:183). Latency per query not measured: MY ESTIMATE 10-60 ms for ~16 tokens (2*300M*16 = 9.6 GFLOP, launch-overhead dominated). CPU alternatives (no NPU contention): multilingual-e5-small via ort ~20 ms (2*118M*16=3.8 GFLOP); static model2vec <1 ms but weaker on Polish.
- **Unverified**: whether Lemonade's `max_loaded_models` (default 1 per type, tray_ui.h:119; router.cpp:405 evicts LRU per ModelType) lets an embedding model coexist with the LLM on the NPU. Types are separate pools so probably yes; NPU context sharing with a 2nd flm process is untested. CPU embedding avoids the question.
- Design: store (embedding of normalised utterance with numbers replaced by `<N>`) -> (tool, arg template). Take top-1 if cos >= tau AND slot regex fills all args AND top1-top2 margin; else LLM. Per-user learned shortcuts: after a successful LLM turn with a single CONFIRMS tool and no user retry within ~10 s, insert the pair (free self-training set). Never cache state-dependent phrasing ("a bit lower") or results of read tools (weather).
- Gain: same per-hit as L1, hit rate L1 + repeats (+3-10 pts MY ESTIMATE) -> **0.4-0.8 s mean (Qwen)** on top. Risk: medium (a near-miss "volume 30" vs "volume 80" with high cosine - hence the slot regex must own the numbers). Effort medium (3-5 days). Works today yes.

#### L3. Templated replies, incl. Polish (extend quick_confirm)
- agent.rs:1341-1343 turns quick_confirm off for Polish because tool result strings are English. 53/386 = 13.7% of prompts are Polish single-CONFIRMS turns that pay a full second call.
- Saving per hit = call2 = 0.65 + ~20 tok -> **2.2 s Qwen / 1.4 s Gemma**; mean **0.30 s Qwen / 0.19 s Gemma**.
- Fix: give each CONFIRMS tool a `confirm_pl(&Args, &Result) -> String` (30 tools, a table of format strings) and have the tool return structured data. Risk very low. Effort low (1 day). Works today yes. (Also lets you drop the `reply_language == English` guard at line 1344.)
- Extension: read-only tools with fixed shape (get_battery, get_volume, get_weather, time) can also use templates -> skip call2 for the "lookup + say it" class (~+5% of prompts: get_weather 4, get_status/get_system_info ~4, get_events 5...), but phrasing is duller; do 3-5 tools only.

#### L4. Cascade: Gemma-ft first, Qwen only when unsure
- No eval result files exist in the repo or sandbox (eval.yml uploads `report-*.json` artifacts only; none checked in; `git log --all` has none). **Overlap of failures cannot be computed here** - run `eval` for both, diff per-scenario JSON. I give bounds.
- N=386; Gemma fails 37 @4.0 s; Qwen fails 45 @6.4 s. Let o = common failures (0..37). Oracle cascade (detector knows exactly Gemma's 37 failures, Qwen fixes those it can): accuracy = (386 - o)/386: o=37 -> 90.4% (no gain), o=22 (my guess: hard scenarios correlate) -> 94.3%, o=10 -> 97.4%.
- Realistic detector: escalate when {tool not in routed set, args fail JSON-schema, `repair.rs` had to repair, Gemma's tool != L2 kNN top-1, Gemma answered in text for an action request (`claims_action`, agent.rs:2269)}. **Logprob confidence is NOT available for tool calls on FLM**: protocol_openai_chat.hpp:75 "only content has logprobs; reasoning and tool calls go out with null".
- Example: detector catches 50% of Gemma failures, 10% escalation rate => 38.6 escalated; fixed = 0.5*37*(1-o/37) = 7.5 (o=22); minus ~1 (Qwen breaks a Gemma-right one: Qwen fails ~23 of the 349 Gemma-right = 6.6% x ~20 flagged-but-right) => 349+6.5 = 355.5 = **92.1% (+1.7 pt)** at 4.0 + 0.10 x 6.4 = **4.64 s (+0.64 s)**. At 20% escalation, 70% recall: ~+3 pt, ~5.3 s. Compare Qwen alone = 88.3% @ 6.4 s (Gemma-ft is already better AND faster), so the cascade is a +2-3 pt quality lever costing 0.6-1.3 s, not a speed lever.
- Needs both models resident: Gemma E2B 5.6 GB + Qwen3.5-4B 3.2 GB (model_list.json `footprint`, GB) = 8.8 GB of 16 GB - fits; Lemonade needs `max_loaded_models >= 2` for the LLM type (docs/api/internal.md:213: default 1; swapping = seconds of reload, never). **Unverified**: two flm processes sharing XDNA2. Ship only as sequential cascade.
- Effort: medium; the repo already has an escalation/hand-off path (agent.rs `escalate`, `take_over`, `helper`) to hang this on.

#### L5. Racing / speculative routing with both models concurrently
Memory fits (8.8 GB) but bandwidth does not (MY ESTIMATE: Qwen 13.2 tok/s x ~2 GB int4 weights/token ~26 GB/s; Gemma E2B 26 tok/s x ~1 GB ~26 GB/s; sum 52 > 44.8 GB/s peak) -> each slows 35-50%. A race that ends when the faster finishes gives ~no gain over Gemma alone and burns battery. **Not recommended**. Only legit variant: speculative *prefill* of the second model's prefix while Gemma answers (compute-bound, little bandwidth) to cut the escalation penalty by ~0.65 s TTFT. Effort low once multi-load works.

#### L6. Constrained decoding / jump-forward / forced prefix
Primary-source findings:
- FLM already embeds xgrammar for `tool_choice` / `response_format`: common/chat/chat_grammar.cpp:1276-1290 (`matcher_.FillNextTokenBitmask`); "tool_choice, parallel_tool_calls and response_format become a decoding constraint" (server/rest_handler.cpp:3204).
- FLM does **not** use jump-forward: `accept_forced()` (chat_grammar.cpp:1304, include/chat/decode_constraint.hpp:34) exists only for injecting reasoning-channel tokens (call at common/AutoModel/automodel.cpp:1140). Every grammar-forced skeleton token costs a full decode step.
- xgrammar has the primitive: `GrammarMatcher.find_jump_forward_tokens()` / `find_jump_forward_string()` (/tmp/claude-0/src/xgrammar/python/xgrammar/matcher.py:412-452; tests/python/test_jump_forward_tokens.py). llama.cpp: no grammar jump-forward (only reasoning-budget forced tokens, common/reasoning-budget.h:25-40; ngram/lookup speculation at tools/server/README.md:165,289).
- Size: a Qwen call `<tool_call>\n{"name": "set_volume", "arguments": {"percent": 30}}\n</tool_call>` is ~26 tokens (MY ESTIMATE); the model really chooses only name (~3 tok) + value (~2-3 tok); ~17 are forced skeleton. At 76 ms/tok = **~1.3 s Qwen per tool call** (call1 2.5 s -> ~1.2 s). Gemma format is shorter (~14 tok, ~7 forced) = **~0.27 s**. A jump of k forced tokens could run as a k-token prefill chunk (~k/920 s + launch) instead of k decode steps. Needs a patch to FLM's C++ decode loop (cannot go through Lemonade; candidate upstream PR). Effort high; not available today.
- Client-side prefill via the API: FLM supports vLLM's `continue_final_message` (rest_handler.cpp:565-605). Accepted with `tool_choice=auto` plus tools; rejected with `tool_choice=required|function`, `response_format`, or when the last assistant message already has `tool_calls` (lines 597-607). So send assistant content = `<tool_call>\n{"name": "set_volume", "arguments": {"percent": ` (raw template text) and the model decodes only the value. With a router-chosen name: Qwen saves ~13-15 tokens = **~1.0-1.1 s per call** (Gemma ~0.3-0.4 s). Without a router (prefix to `{"name": "` only) ~5 tokens = 0.4 s Qwen.
  - **Unverified, 10-minute experiment**: (a) whether FLM's output parser treats the prefilled opener as part of the call (header of include/chat/chat_continue.hpp says the continued `turn` = template opening + message text, suggesting yes; test/chat_continue/test_chat_continue.cpp only covers whitespace before a call, lines 270-271, 317-320); (b) exact Gemma-4 call syntax (needs the model's chat_template.jinja; HF blocked here). Test: POST /v1/chat/completions with `messages=[..., {"role":"assistant","content":"<tool_call>\n{\"name\": \"set_volume\", \"arguments\": {\"percent\": "}]`, `continue_final_message:true`, `tools=[...]`, check `tool_calls` in the reply.
  - Risk: a wrong router name locks the model in. Best use is the middle band of L2 (kNN cos between tau_lo and tau_hi), where we do not trust the router enough to skip the LLM but the prefix removes ~12 decode tokens.
- Alternative: shrink the offered tool list to the routed one (`forced_schemas`, agent.rs:1471) - changes the prompt, loses the prefix cache (cold 7.5k prefill = 6.4 s). Net negative; skip.

#### L7. Streaming / perceived-latency UX (no true change)
- FLM emits each tool call as ONE delta (protocol_openai_chat.hpp:88; flm.rs:599-629 accumulates), so **a chip or optimistic execution cannot start before call1 finishes decoding** (~1.6-2.5 s). A reply written through the `reply` tool is also one delta, so TTS cannot start on its first sentence; plain `content` replies do stream. Consider letting call2 be plain content so TTS starts at the first sentence (perceived -0.5 to -1 s on long replies).
- Cheap wins: instant earcon/"thinking" state at hotkey-down (0 ms); play a canned "ok" once a CONFIRMS tool is chosen (reversible via `undo`); for chains, speak step-1 text while step 2 decodes.
- Perceived saving only; effort low-medium; works today yes.

#### L8. Prefill warm-up beyond what exists
- Already done at window open. Gaps: (a) when `activate()` (agent.rs:1515) adds a tool group the prompt tail changes -> partial prefix hit; a background `warm()` there avoids a ~1-3 s prefill on the next request; (b) re-`warm()` on hotkey-down if idle > N minutes (prefix slots can be evicted/spilled: server/kv_spill.cpp); (c) NPU power: I did not find the amdxdna autosuspend delay by grep (unverified) - a 1-token `warm()` ping every ~2 min would keep the context hot on battery at ~0.65 s NPU time per ping (~20 s/hour, MY ESTIMATE).
- Gain: avoids a cold 6.4 s first request after idle; ~0 steady state.

#### L9. Output length / formatting / names
- Every output token = 76 ms Qwen / 38 ms Gemma. Cap replies ("one short sentence, <=8 words"): 20 -> 10 tok saves **0.76 s Qwen / 0.38 s Gemma on turns that still need call2** (~55% of requests => ~0.4 / 0.2 s mean). Polish costs more tokens/word (MY ESTIMATE ~1.8-2x).
- Pretty JSON: the model emits its template's call format; nothing to gain. Argument defaulting (omit optional args in schemas/examples): ~2-5 tok/call = 0.15-0.4 s Qwen.
- One-token tool names: renaming to short common words saves ~2-3 tok/call = ~0.2 s Qwen / 0.1 s Gemma; for Gemma-ft needs re-ft (alias map at the agent boundary). Effort medium, gain small; bundle with the next ft run.
- Overlaps L3 for CONFIRMS tools (already templated).

#### L10. Other projects
- Home Assistant Assist: sentence-template matching (hassil, https://github.com/OHF-Voice/hassil: `(a|b)`, `[optional]`, `{slot}`) before any LLM; their LLM agents have a "prefer handling commands locally" option (HA docs page unreachable here - name from memory, unverified). That is L1/L2.
- Rhasspy/Mycroft (Padatious/Adapt), Apple/Google on-device assistants: intent-classifier-first with LLM for open-ended; same pattern.
- FLM `/v1/systemone` (d1-omni decision model, server/server_routes.cpp:279) requires FLM started with `--decision d1-omni:600m` etc. (error text rest_handler.cpp:1249); Lemonade passes `--decision` only for models labelled `decision` (flm_arg_resolver.cpp:185) and cannot take extra flags. d1-omni 600m footprint 3.0 GB (model_list.json) vs 0.6 GB for the embedding model; its schema is a decision/question-type API, not verified as a tool router. Prefer L1/L2.
- ToolSpec/OoO-Spec (arXiv 2604.13519, per BRIEF): speculative tool-call decoding, same family as L6.

### 3. Priority table (this laptop)

| # | lever | mean s/request saved (Qwen / Gemma) | acc. risk | effort | works today |
|---|---|---|---|---|---|
| L1 | regex+slot fast path (measured 9.8% hit, 92% -> ~100% precision after fixes) | 0.30 / 0.20 (1.1 / 0.7 if real use is 35% simple) | very low | 1-2 d | yes |
| L3 | Polish templated confirms (13.7% of eval) | 0.30 / 0.19 | very low | 1 d | yes |
| L2 | embedding kNN router + learned shortcuts | +0.4-0.8 / +0.3-0.5 over L1 | low-med | 3-5 d | yes (CPU embed); NPU embed unverified |
| L9 | terse replies / defaults / short names | 0.4 / 0.2 | low | 0.5-3 d | yes (names need ft) |
| L6a | `continue_final_message` call-prefix, medium-confidence band | ~1.0 per affected call (Qwen), 0.35 (Gemma); band ~5% => ~0.05 mean | med | 1-2 d + experiment | unverified, test first |
| L6b | real jump-forward in FLM decode loop | ~1.2 / 0.3 per tool-call turn (~65% of turns => 0.8 / 0.2) | none | high (C++ upstream) | no |
| L4 | Gemma->Qwen cascade | **slower by 0.6-1.3 s** for +2-3 pt accuracy | - | med | needs 2 loaded LLMs (unverified) |
| L5 | concurrent race | negative | - | - | no |
| L7 | UX tricks | 0 true, large perceived | none | low-med | yes |
| L8 | extra warm/keepalive | ~0 steady state; avoids 6.4 s cold | none | low | yes |

Stacking L1+L3+L2+L9 on the eval mix: MY ESTIMATE ~20-25% of request time on Qwen (~1.0-1.5 s), ~15-20% on Gemma (0.6-0.9 s); the levers overlap on the same hit set so do not sum 1:1. Accuracy neutral-to-positive since the fast path is deterministic.

### 4. Experiments to run (cheapest first)
1. Prefilled call prefix: the curl in L6 against Qwen3.5-4B on :13305; check `usage` for decoded tokens.
2. Add a `fast` variant to core/eval/variants.json that runs `route()` before the model; re-run the 386 scenarios for real hit/error rate and per-scenario seconds (RoundStat per round already recorded, agent.rs:2062 area).
3. Dump per-scenario pass/fail for Gemma-ft and Qwen from the same commit and compute failure overlap `o` (L4 hinges on it).
4. Read the NPU's runtime-PM `power/autosuspend_delay_ms` on the real laptop before deciding on a keepalive ping.

### Not verified
- Gemma decode ~26 tok/s (assumed 2x Qwen) and Gemma call-format token counts.
- NPU latency of embedding models; coexistence of two flm processes on XDNA2.
- Whether FLM's parser recognises a prefilled call opener.
- HA "prefer local" option name; xdna autosuspend delay.
- Real-world share of simple commands (only the eval set was measurable).

