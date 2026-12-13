# Local llama.cpp runtime

Extract the official llama.cpp server distribution here with llama-server.exe (Windows) or llama-server (Linux) directly in this directory and all required libraries alongside it. Runtime binaries are ignored by Git.

Windows x64: use the root setup-runtime.ps1 script with `-Backend auto|cpu|cuda|cuda13|vulkan|rocm|sycl` (choose one). AMD RX 6700 XT and other RDNA2 cards should start with Vulkan; ROCm requires an officially compatible GPU and driver. CUDA 12.4 is retained for Pascal. Use `-SideBySide` to install into runtime/<backend>/ without replacing the existing runtime. Use `-Force -SideBySide` to replace just that backend. Agenthera's Models settings lists installed distributions; Inference allows automatic or explicit device IDs.

Linux: extract the corresponding official CPU, Vulkan, CUDA, ROCm or SYCL distribution in a separate runtime directory and select its server executable. Install the matching host driver/runtime dependencies. Check Runtime logs for device IDs and free VRAM. Backend-specific features depend on llama.cpp and driver support.
