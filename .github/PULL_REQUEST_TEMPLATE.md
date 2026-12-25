## Summary
<!-- What does this PR change and why? -->

## Verification
- [ ] `CI Required Gate` (`python`, `rust`, `frontend`, `ops-and-config`) passes
- [ ] `Security Required Gate` (`rust-audit`, `python-audit`, `npm-audit`, `python-sast`, `secret-scan`) passes
- [ ] If CUDA / NVDEC / RTSP / TensorRT / 5MP pipeline code changed: verified on GPU hardware (`gpu-hardware-tests.yml` or local workstation)
- [ ] Counting / DB / shift log invariants remain preserved (`200ml -> 60 packets`, replay isolation, single-owner `flock`)
