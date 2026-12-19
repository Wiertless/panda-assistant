# Sources — Panda speed research (heavy), 2026-12-19

Link lists from each topic report (A FLM internals, B speculative, C agent protocol, D models, E hardware/OS, F quantization, G clever). Local paths refer to shallow clones of FastFlowLM cd13ae3, lemonade bc44405, xdna-driver, xgrammar, llama.cpp e922afc. Sites unreachable from the sandbox are noted in the main document.

## A — flm-internals

- FLM repo (ROCm/FastFlowLM, main `cd13ae3f`): https://github.com/ROCm/FastFlowLM
- `src/common/AutoModel/modeling_qwen3_5vl.cpp:722-745` (4 forward() preamble), `:842-1058` (speculative loop, chooser), `:833-840` (FLM_DISABLE_SPECULATION)
- `src/include/AutoModel/modeling_qwen3_5vl.hpp:144-149` (prompt_trim_tokens = 4 with thinking off)
- `src/common/AutoModel/automodel.cpp:969-1062,1093-1156,1158-1196` (mask, `_sample_draft`, `_force_token`, `make_constraint`), `:495` (FLM_DISABLE_PREFIX_SLOTS)
- `src/common/chat/chat_constraint.cpp:225-301`, `chat_grammar.cpp:940-1000,1245-1385,1433-1470`, `src/include/chat/decode_constraint.hpp` (constraint API)
- `src/include/causal_lm.hpp:67-124` (speculation hooks, vtable ABI warning)
- `src/common/npu_device.cpp:81-124` (pmode ignored on Linux)
- `src/common/AutoModel/modeling_gemma4e_dflash.cpp:19-22,66+` (FLM_DFLASH, split draft/verify/commit loop)
- `src/include/models/gemma4e_dflash/flm/aie2p/gemma4e_dflash.hpp:134-160` (dflash_draft/verify/commit)
- `flm-dev-kit/FLM_DLL/detail/qwen3_5vl_npu/{qwen3_5vl_npu.cpp,qwen3_5vl_speculate.hpp,qwen3_5vl_speculate_impl.hpp,qwen3_5vl_model_def.hpp}` (decode forward 282-371, state restore 727-761, tap window, cost model 45-53, fallback 172-173/692-699)
- `flm-dev-kit/FLM_DLL/detail/gemma4e_npu/gemma4e_npu.cpp:317-399,560-640` (Gemma decode/prefill), `gemma4e_dflash/mtp_draft.hpp:26` (1024 window)
- `flm-dev-kit/FLM_Xclbin/Qwen3_5/qwen3_5_decoding/models/qwen3.5-4b.h`, `flm-dev-kit/FLM_Xclbin/Gemma4/decoding/models/gemma4-e2b.h`, `.../verify_decoding/{README.md,models/gemma4-e2b.h}` (shapes, E4B verify layer, E2B param file)
- `src/model_list.json`, `src/xclbins/*` (catalog and which models ship `verify.xclbin`)
- Docs: `docs/docs/instructions/server/{prefix_cache.md,structured_output.md,request_parameters.md}`, `docs/docs/instructions/cli.md`, `docs/docs/models/{flash.md,gemma4-mtp.md,nemotron3.5-bolt-dflash.md}`, `docs/docs/benchmarks/{qwen3.5_results.md,gemma4_results.md,flash_results.md,lfm3_results.md,inkling_results.md,nemotron3.5-bolt-dflash_results.md}`
- Commits: `df5217ee` (prefill to 40 % roofline, v1.0.17 line), `6ac71d95` (#1240 qwen3.5-dflash2:4b), `2c968aed`, `84acd72c`, `b65dc36f`, `eb9ed1bb`, `0fda08c2` (branch `feat/qwen3.5-9b-dflash2` @ `81447a5c`), `ed776441`, `07be6d57`, `792054cb`
- Lemonade (lemonade-sdk/lemonade, local clone 2026-12-18): `src/cpp/server/backends/fastflowlm/flm_arg_resolver.cpp:100-198`, `fastflowlm_server.cpp:149-215`, `fastflowlm_models.cpp:624-650`, `src/cpp/server/utils/platform/process_linux.cpp:185-210`, `src/cpp/resources/defaults.json:28-32`, `docs/dev/backends-reference.md:129`, `docs/dev/specs/model-management.md:1575`
- xdna-driver (local clone): `drivers/accel/amdxdna/aie2_pm.c:90-130`, `aie2_solver.c:101-153`, `npu4_regs.c:80-90`, `npu6_regs.c:68`, `include/uapi/drm/amdxdna_accel.h:499-505,1039-1049`
- xgrammar (local clone, deepened): `include/xgrammar/matcher.h:152-163`; commit `f294c51` (jump-forward tokens, 2026-10-12, #980); FLM pins `97787376` (2026-09-22). https://github.com/mlc-ai/xgrammar
- Google Gemma 4 E2B MTP assistant (web search result): https://huggingface.co/google/gemma-4-E2B-it-assistant

## B — speculative

- /tmp/claude-0/src/FastFlowLM/src/model_list.json:981-1055 (gemma4-mtp, gemma4e-mtp-flash), :1056-1130 (gemma4e-flash), :1275-1312 (qwen3.5-dflash2), :1541-1610 (qwen3.8-mtp/dflash2) - catalog entries, E4B-only MTP.
- /tmp/claude-0/src/FastFlowLM/docs/docs/models/qwen.md:500-543 - official DFlash2-4B card: 1.37x avg, ctx caveats (2.1/2.7/3.2 tok/step bars), draft window 2048, prefix-cache cold start, CPU parts.
- /tmp/claude-0/src/FastFlowLM/docs/docs/benchmarks/qwen3.5_results.md:138-160 - per-group DFlash2 speedups (tool calls 2.12x), v1.0.17 verify faster.
- /tmp/claude-0/src/FastFlowLM/docs/docs/models/gemma4-mtp.md - E4B MTP card: 1024 window, K=3, tool call 2.18x, multi-turn degradation, flash variant drops tools.
- /tmp/claude-0/src/FastFlowLM/docs/docs/benchmarks/nemotron3.5-bolt-dflash_results.md - DFlash on Gemma-E4B base vs ctx (1.74x->1.33x), AL table.
- /tmp/claude-0/src/FastFlowLM/flm-dev-kit/FLM_DLL/detail/qwen3_5vl_npu/qwen3_5vl_speculate_impl.hpp:45-53,172-173,483,692-697,727-784 - cost model, fallback env vars, hook point, stats.
- /tmp/claude-0/src/FastFlowLM/flm-dev-kit/FLM_DLL/detail/qwen3_5vl_npu/qwen3_5vl_speculate.hpp:114,168 - TAP_WINDOW 2048, fb_cycles=8.
- /tmp/claude-0/src/FastFlowLM/flm-dev-kit/FLM_DLL/detail/qwen3_5vl_npu/qwen3_5vl_prime.hpp - prompt prime on prefill matmul context.
- /tmp/claude-0/src/FastFlowLM/flm-dev-kit/FLM_DLL/detail/gemma4e_dflash/mtp_draft.hpp:26-27,139 and mtp_draft.cpp:457-460 - kMaxAssistantContext 1024, E4B-only check.
- /tmp/claude-0/src/FastFlowLM/flm-dev-kit/FLM_DLL/detail/gemma4e_dflash/gemma4e_dflash_spec.cpp:233-244 and README.md - Gemma guard cost model, DFlash cycle description.
- /tmp/claude-0/src/FastFlowLM/src/common/AutoModel/modeling_qwen3_5vl.cpp:640-670,833-1020 - wrapper speculative loop, sampler/grammar chooser, SPEC_MAX_DRAFT=7, FLM_DISABLE_SPECULATION.
- /tmp/claude-0/src/FastFlowLM/docs/docs/instructions/server/request_parameters.md:47,110 and prefix_cache.md:53-64 - spec with grammar/penalties; prefix cache flags/env.
- /tmp/claude-0/src/FastFlowLM/flm-dev-kit/FLM_Q4NX_Converter/{convert_dflash2.py,convert_gemma4_mtp.py} - converters.
- /tmp/claude-0/src/llama.cpp/docs/speculative.md, common/speculative.cpp (impl structs l.180-2937), common/common.h:182-195, common/ngram-map.cpp, ngram-mod.cpp, ngram-cache.cpp - reference spec designs (EAGLE-3, DFlash/2, DSpark, LiliCorr, MTP, ngram-*), synthetic-acceptance flags.
- /tmp/claude-0/src/xgrammar/python/xgrammar/matcher.py:412-450 - find_jump_forward_string/tokens.
- https://arxiv.org/abs/2604.13519 - ToolSpec (schema-aware FSM + retrieval drafting, training-free, up to 4.2x) [search snippet].
- https://arxiv.org/pdf/2608.00814 - OoO-Spec (Qwen3-0.6B sidecar, 2.46-5.34x, mean 3.89x vs ToolSpec 2.95x) [search snippet].
- https://arxiv.org/pdf/2610.07086 - SchemaFill slot-parallel spec, up to 4.05x [search snippet].
- https://arxiv.org/abs/2602.06036 and https://github.com/z-lab/dflash - DFlash block-diffusion drafter (ICML 2026).
- https://huggingface.co/z-lab/Qwen3.5-4B-DFlash - z-lab Qwen3.5-4B DFlash drafter; https://huggingface.co/mgoin/Qwen3-4B-speculator.dflash2 - DFlash2 training via vllm-project/speculators.
- https://docs.nvidia.com/nemo/automodel/recipes-e2e-examples/dflash-speculative-decoding - DFlash drafter training recipe (target-regenerated data, frozen embed/lm_head).
- https://ai.google.dev/gemma/docs/mtp/mtp and https://huggingface.co/srmiles/gemma-4-E2B-it-assistant-GGUF - Google E2B MTP assistant exists (4-layer drafter, Apache-2.0) [search snippets].

## C — agent-protocol


Panda repo (`/home/user/panda-assistant`, HEAD 53a29fe):
- `core/src/agent.rs:614-672` `system_message` (prompt order and volatile tail); `:694-745` tool schemas/routing; `:813-837` `warm`; `:1044-1405` `run_turn` incl. reply tool (:1060-1097) and `quick_confirm` (:1337); `:1699-1778` `stream`; `:1879-1960` `run_call`; `:2009` `final_reply_schema`.
- `core/src/flm.rs:140-148` ALL_TOOLS_CTX_LEN rationale; `:200-262` `ChatOptions`/`serve_command`; `:528` `Usage`; `:539-634` `SseParser`; `:1170-1230` request body.
- `core/src/service.rs:381-410` `make_agent` (route_tools = ctx < 16384); `:644-668` `preload` -> `warm`.
- `core/src/tools/mod.rs:185-216` `CONFIRMS`; `core/src/context.rs` `system_context`.
- `core/eval/scenarios.json` (180 scenarios, 206 paraphrases); `core/eval/variants.json`; `README.md` (lines 57-74 prompt, speed log, "Every tool, every time"; Models section).
- `app/src/window.rs:1233-1241` preload only while not loaded.

FastFlowLM (`/tmp/claude-0/src/FastFlowLM`, cd13ae3):
- `src/common/prefix_slot_cache.cpp:17-18,216` and `src/include/prefix_slot_cache.hpp:93,103` slot defaults and prefix matching.
- `src/server/prefix_cache_usage.hpp`, `src/server/protocol_openai_chat.hpp:60-110,195-207` streaming deltas and `usage.flm_prefix_cache`.
- `src/common/chat/chat_msg.cpp:20-54` and `chat_parser.cpp:493` incremental tool-call deltas.
- `src/common/chat/chat_format.cpp:306-343`, `chat_continue.cpp`, `src/server/rest_handler.cpp:565-606` `continue_final_message`.
- `src/common/chat/chat_grammar.cpp` and `src/include/chat/decode_constraint.hpp` mask-based `tool_choice` constraint.
- `src/server/accelerator_queue.hpp` FIFO admission.
- `src/test/message_roles/templates/qwen3_5.jinja:46-60` tools-before-system template.

Lemonade (`/tmp/claude-0/src/lemonade`, bc44405):
- `src/cpp/server/backends/fastflowlm/fastflowlm_server.cpp:222-234,419-470` model-name rewrite and usage injection.
- `src/cpp/server/backends/fastflowlm/flm_arg_resolver.cpp:122-141` allowed `flm_args`.
- `src/cpp/server/streaming_proxy.cpp:173-` SSE passthrough with heartbeat; `src/cpp/server/chat_context.cpp:70-90` llama-only field injection; `src/cpp/server/router.cpp:2162-2200` request path.

amdxdna driver (`/tmp/claude-0/src/xdna-driver`):
- `drivers/accel/amdxdna/amdxdna_pm.c:13,141` 5 s autosuspend; `aie2_pci.c:353,519` hw start/resume.

Tokenizer reference ids: `/tmp/claude-0/src/llama.cpp/models/ggml-vocab-qwen35.gguf` (+ `.out`).

Scratch artefacts (session scratchpad `/tmp/claude-0/-home-user-panda-assistant/19005edd-36cb-5187-9912-2eee951d7a7a/scratchpad/`): `bpe.py` (tokenizer), `fmt.py` (call-format token counts), `model.py` (latency model).

## D — models

- /tmp/claude-0/src/FastFlowLM/src/model_list.json (commit cd13ae3f7, 2026-12-18) - full FLM catalog, all sizes/quant/ctx/tools flags
- /tmp/claude-0/src/FastFlowLM/docs/models.md - family list/blurb
- /tmp/claude-0/src/FastFlowLM/docs/docs/benchmarks/{qwen3.5,gemma4,lfm3,lfm2,minicpm5,minicpm-v-4.7,bonsai,nanbeige4.1,phi4,llama3,qwen3,inkling,nemotron3.5-bolt,nemotron3.5-bolt-dflash,qwen4,flash}_results.md - decode/prefill tables (Strix Halo; Krackan section in minicpm5_results.md)
- /tmp/claude-0/src/FastFlowLM/docs/docs/models/bonsai.md, minicpm.md - model cards (tool support, quant)
- /tmp/claude-0/src/FastFlowLM/flm-dev-kit/FLM_Q4NX_Converter/README.md, configs/*.json - supported architectures, GGUF->q4nx steps, custom model registration
- /tmp/claude-0/src/FastFlowLM/flm-dev-kit/FLM_DLL/detail/llama_npu/llama_model_def.hpp:108-141 - hard-coded hidden-size/head-dim kernels (why MiniCPM5-2B is not drop-in); detail/hunyuan_npu/hunyuan_model_def.hpp:8-18 - config-driven Llama-shaped engine
- /tmp/claude-0/src/FastFlowLM/src/create_new_model.md, flm-dev-kit/FLM_DLL/ADDING_A_NEW_MODEL.md - what adding a new architecture requires (prebuilt engine .so + xclbins)
- /tmp/claude-0/src/llama.cpp conversion/qwen.py, conversion/minicpm.py:64, src/llama-arch.cpp:46 - HF->GGUF support for qwen35 and MiniCPM5MoE
- https://huggingface.co/Qwen/Qwen3.5-2B , https://huggingface.co/Qwen/Qwen3.5-4B (search snippets) - BFCL-V4 / TAU2 for 0.8B/2B/4B (thinking)
- https://huggingface.co/openbmb/MiniCPM5-2B (+mirrors) - 2B dense, BFCL v4 66.6 and comparison row incl. Gemma-4-E2B 36.6, Qwen3.5-4B 56.8 (snippet)
- https://huggingface.co/openbmb/MiniCPM5-15B-A2.5B - BFCL v4 ~65.1, avg 64.4 vs Qwen3.6-35B-A3B 59.9 (snippet, column alignment unverified)
- https://www.marktechpost.com/2026/09/07/openbmb-releases-minicpm5-2b-a-2-52b-dense-model-averaging-53-9-across-34-benchmarks-and-built-to-run-on-device/ and https://www.mindstudio.ai/blog/minicpm5-2b-benchmarks-review - 2B review, MMLU-Pro caveat
- https://ai.google.dev/gemma/docs/core/model_card_4 - Gemma 4 tau2: E2B 24.5, E4B 42.2
- https://research.nvidia.com/labs/nemotron/Nemotron-3.5-Bolt-E4B-4GB/ (+ technical report PDF) - Bolt = Gemma4-E4B post-train; When2Call-MT numbers; tau2 52.32 vs 38.72 vs 61.74 via hackernoon snippet
- https://huggingface.co/LiquidAI/LFM2.5-8B-A1B and https://www.liquid.ai/en/blog/lfm2-5-8b-a1b - 1.5B active/8.3B total, BFCLv4 49.73, tau2 telecom 88.07
- https://www.liquid.ai/en/blog/lfm2-5-2-6b ; https://docs.liquid.ai/lfm/key-concepts/tool-use.md - LFM2.5/LFM3 tool format
- https://huggingface.co/nanbeige/nanbeige4.1-3b and https://arxiv.org/abs/2602.13367 - Nanbeige BFCL-V4 56.50, tau2 48.57, en/zh
- https://ai.google.dev/gemma/docs/functiongemma/model_card and https://developers.googleblog.com/a-guide-to-fine-tuning-functiongemma/ - FunctionGemma 270M BFCL, 58->85% after FT
- https://huggingface.co/blog/ibm-granite/granite-4-nano - Granite 4.0 1B BFCLv3 54.8
- https://huggingface.co/prism-ml/Bonsai-8B-gguf and https://www.theregister.com/2026/04/04/prismml_1bit_llm/ - Bonsai 1-bit claims (BFCL 65.7 vendor, unverified)
- https://unsloth.ai/docs/de/modelle/qwen3.5/fine-tune (and zh/fr mirrors) - Qwen3.5 LoRA VRAM (2B 5GB, 4B 10GB), T4 kernel-compile and fp16 caveats
- https://swift.readthedocs.io/en/v4.4/BestPractices/Qwen3_5-Best-Practice.html - flash-linear-attention >=0.4.2 requirement
- https://huggingface.co/ClarkBear/gemma4-e2b-mobile-actions-200 ; https://huggingface.co/cloudsurf-software/CloudSurf-4B-FC - Gemma4 LoRA function-calling fine-tune examples (self-reported)
- https://codesota.com/polish-llm ; https://arxiv.org/pdf/2608.07763 ; https://arxiv.org/html/2505.02550v2 ; https://arxiv.org/pdf/2501.02266 - Polish evaluation resources (no small-model numbers for our candidates found)
- https://gigazine.net/gsc_news/en/20260303-qwen-3-5-small ; https://artificialanalysis.ai/articles/qwen3-5-small-models - Qwen3.5 small release 2026-03-02, 201 languages

## E — hardware-os

- https://github.com/ROCm/FastFlowLM/issues/629 - [Linux/Kraken] decode ~50% of official on dual-channel DDR5-5600 (the "half speed" report); full hardware list, turbo +7.7%.
- https://github.com/ROCm/FastFlowLM/issues/625 - Qwen3.6-35B-A3B ~3x slower, Windows/Linux comparison comments, xrt-smi validate op/s 46K vs 77K/88K turbo.
- https://github.com/ROCm/FastFlowLM/issues/636 - XDNA2 perf observations: validate table, host dispatch counts, #720 footprint, #743 data.
- https://github.com/ROCm/FastFlowLM/issues/514 - "Cannot change npu power mode" on Linux; turbo +0.1% decode / +3% prefill; +~4 W for ~5%.
- https://github.com/ROCm/FastFlowLM/issues/1362 - Krackan dual-channel 2x32 GB DDR5-5600 qwen4/DFlash2 numbers.
- https://github.com/ROCm/FastFlowLM/issues/1548 - data fabric sync flood on HX 370; maintainer suggests `power/control=on`, pmode balanced/powersaver, HMB off.
- https://github.com/ROCm/FastFlowLM/issues/1199 - Windows-only pmode hang (title only; confirms pmode path is Windows).
- https://github.com/amd/xdna-driver/issues/1817 - 4 KB vs 2 MB page DMA translation limit; Krackan Linux 2 MB read 96.9 GB/s.
- https://github.com/amd/xdna-driver/issues/1805 - runtime PM/autosuspend vs DPM H-clock SMU timeouts; `power/control=on` workaround; fix in main.
- https://github.com/amd/xdna-driver/issues/1306 - gemm 21.3 vs 51.0 TOPS due to clock ramp after DPM raise; settle wait fix.
- https://github.com/amd/xdna-driver/issues/629 - create_ctx +70 ms with runtime PM (2025).
- https://github.com/amd/xdna-driver/issues/1605 - NPU timeouts with concurrent ROCm GPU load (title only).
- https://github.com/torvalds/linux/commits/master/drivers/accel/amdxdna - in-tree commit titles Aug-Nov 2026.
- /tmp/claude-0/src/FastFlowLM/src/common/npu_device.cpp:29-140 - pmode only on _WIN32.
- /tmp/claude-0/src/FastFlowLM/docs/docs/benchmarks/qwen3.5_results.md - published Qwen3.5 decode/prefill, Strix Halo v1.0.14 vs v1.0.15.
- /tmp/claude-0/src/FastFlowLM/src/model_list.json - model footprints (4B 3.2 GB, 2B 1.9, 9B 7.6, Gemma4-E2B 5.6).
- /tmp/claude-0/src/FastFlowLM/docs/docs/install_lin.md, docs/linux-getting-started.md, docs/core-setup-linux.md - kernel 7.0+/DKMS/firmware 1.1/memlock requirements.
- /tmp/claude-0/src/xdna-driver/drivers/accel/amdxdna/{aie2_pm.c,aie2_pci.c,aie2_solver.c,amdxdna_pm.c,amdxdna_drm.c,npu4_regs.c,npu6_regs.c,amdxdna_iommu.c,amdxdna_gem.c,amdxdna_sensors.c} - DPM table, power-mode logic, autosuspend 5000 ms, SVA/HMM memory path, sensors via amd_pmf.
- /tmp/claude-0/src/xdna-driver/include/uapi/drm/amdxdna_accel.h:499-505, 1040, 1136 - power mode UAPI.
- /tmp/claude-0/src/xdna-driver/src/shim/device.cpp:974-995 - shim get/set power mode.
- /tmp/claude-0/src/xdna-driver/tools/WHENCE - firmware manifest (17f0_20 -> 1.7_npu.sbin.1.1.2.64).
- Commits in /tmp/claude-0/src/xdna-driver (history deepened to 400): a1eea05 (time_quantum_us), f2f96cf (starvation boost), f49f4a1 (CAP_SYS_NICE for RT contexts), d382dec / d0e88bc (HMM timeout / notifier fences).
- Web search results (snippets only): AMD Ryzen AI 5 340 spec via techpowerup.com/cpu-specs/ryzen-ai-5-340.c4005 (DDR5-5600, 89.6 GB/s, dual channel), tomshardware.com Strix Point LPDDR5X-8000 article, Framework knowledge base DDR5-5600 two SODIMM, techpowerup forum on mismatched DIMM capacities (all UNVERIFIED snippets).

## F — quant-vocab

- /tmp/claude-0/src/FastFlowLM @ cd13ae3 (ROCm/FastFlowLM main): `src/detail/lm_head/lm_head.cpp`; `flm-dev-kit/FLM_DLL/detail/qwen3_5vl_npu/{qwen3_5vl_npu.cpp, qwen3_5vl_npu_sequence.cpp, lm_head_q4k.hpp, qwen3_5vl_speculate_impl.hpp, speculate/dflash2_draft.{hpp,cpp}}`; `flm-dev-kit/FLM_DLL/include/weight_desc.hpp`; `flm-dev-kit/FLM_DLL/detail/gemma4e_npu/gemma4e_npu_def.hpp`; `flm-dev-kit/FLM_Xclbin/Qwen3_5/decode_switches/README.md`; `flm-dev-kit/FLM_Q4NX_Converter/{README.md,quant.md,configs/qwen3.5_4b.json,configs/gemma4.json,q4nx/models/qwen35.py}`; `src/model_list.json`; `src/common/chat/chat_grammar.cpp`; `src/common/AutoModel/automodel.cpp`; `src/include/AutoModel/model_backend.hpp`; `src/common/tokenizer/tokenizer.cpp`
- https://arxiv.org/abs/2502.14856 — FR-Spec: frequency-ranked speculative sampling (75% LM-head cost cut in draft, ~1.12x over EAGLE-2, no retraining)
- https://github.com/thunlp/FR-Spec — FR-Spec code (named on the HF paper page)
- https://arxiv.org/abs/2408.11796 — LLM Pruning and Distillation in Practice (Minitron; width vs depth; BFCL table not read)
- https://arxiv.org/abs/2407.14679 — Compact Language Models via Pruning and Knowledge Distillation (Minitron)
- https://arxiv.org/abs/2404.16710 — LayerSkip (cited from memory, not fetched)
- https://huggingface.co/google/gemma-4-E4B/blob/main/config.json — E4B reference (hidden 2560, 42 layers), seen only via search snippet; E2B config not obtained

## G — clever

- /home/user/panda-assistant/core/src/agent.rs (warm 813; quick_confirm 1337-1360; stream 1699; final_reply_schema 2009; forced_schemas 1471) - agent loop facts
- /home/user/panda-assistant/core/src/tools/mod.rs:185 - CONFIRMS list
- /home/user/panda-assistant/core/eval/scenarios.json - 180 families / 386 prompts used for the census; regex test script /tmp/claude-0/-home-user-panda-assistant/19005edd-36cb-5187-9912-2eee951d7a7a/scratchpad/rx.py
- /tmp/claude-0/src/FastFlowLM/src/server/rest_handler.cpp:565-607,3204 - continue_final_message rules; constraints from tool_choice
- /tmp/claude-0/src/FastFlowLM/src/common/chat/chat_grammar.cpp:1276-1330 - xgrammar bitmask, accept_forced (no jump-forward)
- /tmp/claude-0/src/FastFlowLM/src/server/protocol_openai_chat.hpp:75-100 - logprobs only for content; tool call sent as one delta
- /tmp/claude-0/src/FastFlowLM/src/common/prefix_slot_cache.cpp:16-17 - 4096 MiB / 8 slots prefix cache
- /tmp/claude-0/src/FastFlowLM/src/server/server_routes.cpp:246,279 - /v1/embeddings, /v1/systemone
- /tmp/claude-0/src/FastFlowLM/src/model_list.json - footprints (gemma4 e2b 5.6, qwen3.5 4b 3.2, embed-gemma 0.61/1.8, d1-omni 600m 3.0 GB)
- /tmp/claude-0/src/lemonade/src/cpp/server/backends/fastflowlm/flm_arg_resolver.cpp:181-185 - --embed/--decision flags; lemonade/docs/api/internal.md:213 max_loaded_models default 1; router.cpp:405 per-type LRU eviction
- /tmp/claude-0/src/xgrammar/python/xgrammar/matcher.py:412-452 and tests/python/test_jump_forward_tokens.py - jump-forward API
- /tmp/claude-0/src/llama.cpp/common/reasoning-budget.h:25-40, tools/server/README.md:165,289 - only reasoning-forced tokens; ngram/lookup speculation; no grammar jump-forward
- https://github.com/OHF-Voice/hassil - Home Assistant intent template language (syntax; no benchmarks on the page)
- BRIEF.md measured numbers (13.2 tok/s, 349/386 @4.0 s, 341/386 @6.4 s)
