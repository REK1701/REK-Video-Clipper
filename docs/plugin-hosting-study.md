# Plug-in hosting: paper study

Date: 2026-10-28. Method: reading public documentation only. No code written, nothing downloaded, no Adobe
application inspected. Related: [gaps.md G11](gaps.md#g11-no-plugin-hosting).

Everything below is **found** (a source said it) or **inferred** (my reading, marked as such). Hour figures are
estimates, not measurements.

## 1. What "Premiere plug-ins" are

Premiere has several plug-in families, with different APIs and different costs:

| Family | API | Sources say |
|---|---|---|
| Video effects | After Effects effect API (Premiere supports a portion of it) | Most of Premiere's own effects are After Effects plug-ins. The After Effects SDK is a separate download from the Premiere Pro SDK. |
| GPU effects and transitions | The same API plus GPU extensions | Built on the After Effects API. CUDA and Metal only; the SDK guide says OpenCL support is going away. |
| Audio effects | VST, VST3, Audio Units | Adobe's plug-in help page, as quoted by a search summary (the page itself returned 403 to me). |
| Importers, exporters, export controllers, transmitters, control surfaces | Premiere SDK | Out of scope here; each is its own project. |

Adobe's SDK guide says the APIs are C-compatible and the plug-ins are DLLs on Windows.

## 2. Licence and clean-room findings

- The SDK is downloaded from Adobe's developer console after signing in with an Adobe account.
- An Adobe staff answer in the [Adobe community thread](https://community.adobe.com/t5/after-effects-discussions/after-effects-sdk-license/m-p/14362313)
  says plug-ins built with the SDK may be distributed, but "you just can't distribute our SDK headers and source
  files." Another reply quotes the grant: use for developing and testing "your Developer Software", distribution
  "in object code form only".
- **Nothing I found says whether a *host* (a program that loads plug-ins) may be built from the SDK.** The terms
  are written for plug-in authors. *Inferred:* an open-source host would need the headers in the repo, which the
  terms appear to forbid, so this needs a lawyer or an explicit answer from Adobe, not a guess.
- Our own rules ([CLAUDE.md](../CLAUDE.md): clean-room, "when in doubt, leave it out") point the same way. This
  is the first gate for Adobe-format plug-ins, before any engineering.

## 3. Technical findings

- **Adobe effect plug-ins:** we would implement the host side of Adobe's function tables. *Inferred:* commercial
  suites rely on exact host behaviour, so loading one free plug-in proves little about suites such as Sapphire.
- **GPU path:** Adobe's GPU filters are handed CUDA or Metal device memory. *Inferred:* our GPU path is wgpu, so
  GPU-only plug-ins would not run. CPU fallbacks would, where a plug-in has one. Neat Video's guide notes that one
  non-GPU effect forces the CPU for the effects before it, so this is a known cost for Premiere itself.
- **Crash safety:** plug-ins are native code outside our control. *Inferred:* to keep the never-crash rule, they
  must run in a separate process (frames passed through shared memory), not in the editor process. That adds work
  to every option, and FFI would sit in a new crate allowed to use `unsafe` (ADR-0001 style decision).

## 4. The open alternatives

- **OpenFX:** BSD 3-Clause, stewarded by the Academy Software Foundation. Hosted by Resolve, Nuke, Flame,
  Vegas and others. I found no Rust host or plug-in implementation, and no official statement that Premiere hosts
  OpenFX. Boris FX's product page lists Premiere separately from its OpenFX hosts, which suggests its Premiere
  build is the Adobe-format one. *Inferred:* a Premiere licence of a suite likely does not include the OpenFX
  version, so having bought a plug-in for Premiere would not help in an OpenFX host. Check each vendor.
- **VST3:** moved to the MIT licence in version 3.8 (October 2025), so the old GPLv3 problem is gone. A Rust `vst3`
  binding crate (MIT or Apache-2.0) exists; its README said you supply the SDK folder and libclang. Verify this
  before relying on it. Since Premiere takes VST3 audio plug-ins too, **this is the one place where plug-ins you
  already own would carry over unchanged.**

## 5. Recommendation

1. **Do not start on Adobe-format hosting.** Treat it as blocked on a licence answer, then re-estimate. It is the
   most expensive and least certain option: 60–120 h for a one-plug-in spike, open-ended after that.
2. **VST3 audio hosting first** if any plug-ins you use are audio. Cleanest licence, most reuse of what you own.
   Rough cost: a spike of 20–40 h, production 80–150 h including out-of-process hosting and a plug-in window.
3. **OpenFX second**, if the vendors you use sell an OpenFX version. Spike 25–40 h.
4. The deciding input is **a list of the plug-ins you actually use**, and which hosts each vendor ships for.

## 6. Not verified

- Adobe's current developer terms page and the After Effects SDK download page (not retrievable).
- Adobe's plug-in help page directly (403); the VST/VST3/AU claim comes from a search summary.
- Which parts of the After Effects API Premiere does not support; the SDK guide's last chapter lists them, and I
  could not fetch it.
- Whether the `vst3` crate still needs a separate SDK copy.

## Sources

- [Premiere Pro SDK guide, plug-in types](https://ppro-plugins.docsforadobe.dev/intro/premiere-pro-plugin-types/)
- [Premiere Pro SDK guide, audience](https://ppro-plugins.docsforadobe.dev/intro/sdk-audience/)
- [Premiere Pro SDK guide, GPU backends](https://ppro-plugins.docsforadobe.dev/gpu-effects-transitions/cuda-opencl-metal-opengl/)
- [Adobe community: After Effects SDK license](https://community.adobe.com/t5/after-effects-discussions/after-effects-sdk-license/m-p/14362313)
- [OpenFX on Wikipedia](https://en.wikipedia.org/wiki/OpenFX_(API))
- [VST 3 now under MIT (Sound On Sound)](https://www.soundonsound.com/news/steinberg-adopt-mit-license-vst3)
- [vst3 crate](https://lib.rs/crates/vst3)
- [Boris FX Sapphire host list](https://www.borisfx.com/products/sapphire/)
