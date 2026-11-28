# GPU scaling vs monitor scaling (NVIDIA and AMD, no SDK linking)

Researched 2026-11-17 from primary sources only. Read-only research; nothing here was run against hardware.
Both `nvapi64.dll` and `amdadlx64.dll` exist in `C:\Windows\System32` on this PC (file presence only, not tested).

## Answer

Order of attempts, per display:

1. Find the adapter that drives the display (section 4). Take `adapterId` (LUID) from `QueryDisplayConfig`, then match it to a vendor with the adapter's PCI vendor id (DXGI / `D3DKMTQueryAdapterInfo`; vendor lookup is not covered by the sources below).
2. NVIDIA adapter: use NVAPI `NvAPI_DISP_GetDisplayConfig` / `NvAPI_DISP_SetDisplayConfig`. It is the only documented vendor path with a per-target `NV_SCALING` field. Read first, change only `details->scaling`, call with `NV_DISPLAYCONFIG_VALIDATE_ONLY` first.
3. AMD adapter: use ADLX `IADLXDisplayGPUScaling` (`IsSupported`, `IsEnabled`, `SetEnabled`) obtained from `IADLXDisplayServices::GetGPUScaling`. Optionally `IADLXDisplayScalingMode` (`PRESERVE_ASPECT_RATIO`, `FULL_PANEL`, `CENTERED`) for the GPU scaling sub-mode.
4. CCD (`SetDisplayConfig` with `DISPLAYCONFIG_SCALING_*`) is a vendor-neutral fallback and a read-only source of the current value. Do NOT treat it as the GPU/monitor switch: Microsoft documents it as a scaling intent, and nothing documented maps it to the vendor "GPU scaling" toggle.
5. If none of these work, report "not controllable" in the UI. Do not guess.

Mapping to implement:

- Monitor (display) scaling, NVIDIA: `NV_SCALING_GPU_SCALING_TO_CLOSEST` (1, "Balanced - Full Screen"; header alias `NV_SCALING_MONITOR_SCALING`). Caveat: "Balanced" is not documented as pure monitor scaling. See Unverified.
- GPU scaling, NVIDIA: `NV_SCALING_GPU_SCALING_TO_NATIVE` (2, "Force GPU - Full Screen"; alias `NV_SCALING_ADAPTER_SCALING`), or 3 (centered, no scaling), 5 (aspect ratio), 8 (integer).
- AMD: GPU scaling `SetEnabled(true)` = GPU scaling, `false` = monitor scaling (inferred from the interface name and doc text "GPU scaling uses the GPU to scale up lower resolutions to fit the display"; see Unverified).

Loading without SDK linking:

- NVAPI: `LoadLibraryW("nvapi64.dll")`, `GetProcAddress("nvapi_QueryInterface")` (the only export; documented in NVIDIA header/Sample_Code, name not re-checked here), then query by interface id: `NvAPI_Initialize` 0x0150e828, `NvAPI_DISP_GetDisplayConfig` 0x11abccf8, `NvAPI_DISP_SetDisplayConfig` 0x5d8cf8de, `NvAPI_GPU_GetAdapterIdFromPhysicalGpu` 0x0ff07fde, `NvAPI_Unload` 0xd22bdd7e.
- ADLX: `LoadLibraryW("amdadlx64.dll")`, export `ADLXInitialize` (also `ADLXInitialize2`, `ADLXInitializeWithIncompatibleDriver`, `ADLXInitializeWithCallerAdl`, `ADLXTerminate`, `ADLXQueryVersion`). The ADLX interface is C++ vtables / C `pVtbl`; Rust must hand-define the vtables, order exactly as in the headers (or use AMD's own `amd_adlx` crate from `Samples/rust`, which is a link-time dependency, so copy the vtable layout instead).

## Evidence

### 1. Windows CCD

- Enum: `DISPLAYCONFIG_SCALING` IDENTITY=1, CENTERED=2, STRETCHED=3, ASPECTRATIOCENTEREDMAX=4, CUSTOM=5, PREFERRED=128. https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ne-wingdi-displayconfig_scaling
- Field lives in `DISPLAYCONFIG_PATH_TARGET_INFO.scaling` (path array, not mode array). https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-displayconfig_path_target_info
- `DISPLAYCONFIG_SCALING_CUSTOM`: "Only a hardware vendor's value-add application should use [it], because the value-add application might require a private interface to the driver." This is the closest Microsoft statement about vendor GPU scaling; it implies vendor control is via private interfaces.
- Scaling is "a scaling intent rather than an explicit request": "If the supplied scaling is not supported, SetDisplayConfig uses the graphics adapter's default scaling. When the source and target resolutions ... are the same, SetDisplayConfig always sets identity scaling." Also: "no API exists to get the full list of scaling types that the graphics adapter supports." https://learn.microsoft.com/en-us/windows-hardware/drivers/display/scaling-the-desktop-image
- That page's table: CENTERED/STRETCHED are stored in the CCD database and applied when source and target resolutions differ. ASPECTRATIOCENTEREDMAX is honoured only by WDDM drivers with Windows 7 features, otherwise falls back to adapter default.
- `SetDisplayConfig` flags and use: `SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG [| SDC_SAVE_TO_DATABASE | SDC_ALLOW_CHANGES]`, `SDC_VALIDATE` to test. `ERROR_ACCESS_DENIED` only if the caller lacks console-session/desktop access; no admin requirement is documented. https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setdisplayconfig
- Do NVIDIA/AMD honour CCD scaling as their GPU-scaling switch? Microsoft documents only that the driver may use or ignore the intent. Vendor behaviour is NOT documented in any source found. Unconfirmed.

### 2. NVAPI (NVIDIA/nvapi `nvapi.h`, `nvapi_interface.h`)

Repo: https://github.com/NVIDIA/nvapi (header: https://github.com/NVIDIA/nvapi/blob/main/nvapi.h; ids: https://github.com/NVIDIA/nvapi/blob/main/nvapi_interface.h)

- `NvAPI_DISP_GetDisplayConfig(NvU32 *pathInfoCount, NV_DISPLAYCONFIG_PATH_INFO *pathInfo)`; three-pass usage: call with `pathInfo=NULL` for count, allocate, call again for `targetInfoCount`, allocate `targetInfo`, call again. "SUPPORTED OS: Windows 10 and higher". Id 0x11abccf8.
- `NvAPI_DISP_SetDisplayConfig(NvU32 pathInfoCount, NV_DISPLAYCONFIG_PATH_INFO *pathInfo, NvU32 flags)`. Id 0x5d8cf8de. Flags `NV_DISPLAYCONFIG_FLAGS`: `VALIDATE_ONLY=1`, `SAVE_TO_PERSISTENCE=2`, `DRIVER_RELOAD_ALLOWED=4`, `FORCE_MODE_ENUMERATION=8`, `NV_FORCE_COMMIT_VIDPN=0x10`.
- Structs: `NV_DISPLAYCONFIG_PATH_INFO` (= `_V2`: `version, targetInfoCount, targetInfo*, sourceModeInfo*, IsNonNVIDIAAdapter:1, reserved:31, pOSAdapterID`), `NV_DISPLAYCONFIG_PATH_TARGET_INFO` (= `_V2`: `displayId, details*, targetId`), `NV_DISPLAYCONFIG_PATH_ADVANCED_TARGET_INFO` (`_V1`: `version, rotation, scaling (NV_SCALING), refreshRate1K, flags..., connector, tvFormat, timingOverride, timing`), `NV_DISPLAYCONFIG_SOURCE_MODE_INFO_V1` (also has `scaling`).
- `details` "May be NULL if no advanced settings are required", so scaling is read only when the driver fills `details` on Get (not confirmed; see Unverified).
- `NV_SCALING`: DEFAULT=0 (no change), GPU_SCALING_TO_CLOSEST=1 (Balanced Full Screen), GPU_SCALING_TO_NATIVE=2 (Force GPU Full Screen), GPU_SCANOUT_TO_NATIVE=3 (Force GPU Centered/No scaling), GPU_SCALING_TO_ASPECT_SCANOUT_TO_NATIVE=5, GPU_SCALING_TO_ASPECT_SCANOUT_TO_CLOSEST=6 (Balanced Aspect), GPU_SCANOUT_TO_CLOSEST=7 (Balanced Centered), GPU_INTEGER_ASPECT_SCALING=8, CUSTOMIZED=255. Legacy aliases: MONITOR_SCALING=1, ADAPTER_SCALING=2, CENTERED=3, ASPECT_SCALING=5.
- `NvAPI_GPU_GetScalingCaps` / `NV_SCALING_CAPS` / `NvAPI_DISP_GetScaling`: NOT present in the public `nvapi.h` or `nvapi_interface.h` (grep found nothing). Do not rely on them.
- `NV_MANAGED_DEDICATED_DISPLAY_INFO` / `NvAPI_DISP_GetNvManagedDedicatedDisplays` exist but concern dedicated (VR-style) displays, not scaling. Irrelevant here.
- Admin: the header documents `NVAPI_INVALID_USER_PRIVILEGE` ("doesn't have the required administrator privileges") only on the managed-dedicated-display metadata setter. `NvAPI_DISP_SetDisplayConfig` documents no privilege requirement, and returns only OK / API_NOT_INITIALIZED / ERROR / INVALID_ARGUMENT. Whether a non-elevated process succeeds is untested.
- Non-NVIDIA adapters in the same call: `IsNonNVIDIAAdapter` + `pOSAdapterID` (LUID pointer) and `targetId` (CCD target id) are used for them; for NVIDIA adapters `displayId` is used and `targetId` is ignored.
- Adapter mapping: `NvAPI_DISP_GetDisplayIdByDisplayName` (0xae457190) turns `\\.\DISPLAYn` into an NVAPI displayId; `NvAPI_GPU_GetAdapterIdFromPhysicalGpu` (0x0ff07fde) gives the adapter id of a GPU.

### 3. AMD ADLX (GPUOpen-LibrariesAndSDKs/ADLX `SDK/Include`)

Repo: https://github.com/GPUOpen-LibrariesAndSDKs/ADLX ; headers `IDisplaySettings.h`, `IDisplays.h`, `ADLXDefines.h`, `ADLXStructures.h`. Docs: https://gpuopen.com/manuals/adlx/adlx-sdk-references/adlx-interfaces/display/iadlxdisplaygpuscaling and https://gpuopen.com/manuals/adlx/adlx-sdk-references/adlx-interfaces/display/iadlxdisplayscalingmode/ (the doc pages are huge; the header was read instead).

- DLL `amdadlx64.dll` (`ADLX_DLL_NAMEW` in `ADLXDefines.h`); init exports `ADLXInitialize`, `ADLXInitialize2`, `ADLXInitializeWithIncompatibleDriver(2)`, `ADLXInitializeWithCallerAdl`.
- `IADLXDisplayServices::GetGPUScaling(IADLXDisplay*, IADLXDisplayGPUScaling**)` and `GetScalingMode(IADLXDisplay*, IADLXDisplayScalingMode**)`.
- `IADLXDisplayGPUScaling`: after `IADLXInterface` (`Acquire`, `Release`, `QueryInterface`): `IsSupported(adlx_bool*)`, `IsEnabled(adlx_bool*)`, `SetEnabled(adlx_bool)`. Doc text: "GPU scaling uses the GPU to scale up lower resolutions to fit the display. GPU scaling requires a digital connection (DVI, HDMI or DisplayPort) from the display to the GPU."
- `IADLXDisplayScalingMode`: `IsSupported`, `GetMode(ADLX_SCALE_MODE*)`, `SetMode(ADLX_SCALE_MODE)`. `ADLX_SCALE_MODE`: `PRESERVE_ASPECT_RATIO=0`, `FULL_PANEL=1`, `CENTERED=2`. GPUOpen notes that on some AMD GPUs Display Scaling Mode is mutually exclusive with Radeon Super Resolution.
- `adlx_bool` is C++ `bool` (1 byte). Getting the `IADLXDisplay` for a given monitor goes through `IADLXDisplayServices` (enumerate displays, match by name/EDID/UID; matching to CCD not researched).
- ADL2 equivalents: not researched (no primary-source page fetched). ADLX is AMD's current API; ADL is legacy.
- iGPU "Radeon Graphics" availability: no source states it. `IsSupported` on each interface is the runtime answer; treat `false`/error as "not controllable".

### 4. Hybrid PC (AMD iGPU + NVIDIA RTX 5070 Ti)

- Which API: whichever vendor's adapter physically drives the display's connector (the path's target adapter). Laptop/mux layouts differ: internal panel often wired to the iGPU even when NVIDIA renders; an external port may be wired to the dGPU. Decide per display from the CCD path, not from "which GPU renders".
- `DISPLAYCONFIG_PATH_SOURCE_INFO.adapterId` and `DISPLAYCONFIG_PATH_TARGET_INFO.adapterId` are both `LUID`: "The identifier of the adapter that this source information relates to" / "that the path is on". Use the path's `targetInfo.adapterId` + `targetInfo.id` (target id) as the key. https://learn.microsoft.com/en-us/windows/win32/api/wingdi/ns-wingdi-displayconfig_path_source_info
- LUID is not stable across reboots and is not a vendor id. Resolve vendor by opening the adapter by LUID (`D3DKMTOpenAdapterFromLuid` or DXGI `EnumAdapterByLuid`) and reading the PCI vendor id (0x10DE NVIDIA, 0x1002 AMD). Not covered by the sources above; standard Windows APIs.
- Fallback for a single display name: `DISPLAYCONFIG_TARGET_DEVICE_NAME` / `DisplayConfigGetDeviceInfo` gives monitor path and friendly name for display matching.
- NVAPI quirk: `NV_DISPLAYCONFIG_PATH_INFO.IsNonNVIDIAAdapter` + `pOSAdapterID` shows NVAPI can enumerate paths on non-NVIDIA adapters; do not call it for AMD-driven displays, use ADLX there.

## Unverified

- Whether NVIDIA or AMD drivers react to `DISPLAYCONFIG_SCALING_*` from `SetDisplayConfig` as the control-panel GPU/Display scaling switch (no vendor or Microsoft statement found; needs a test on this PC with `SDC_VALIDATE` then apply, reading back through the vendor API).
- Whether `NV_SCALING_GPU_SCALING_TO_CLOSEST` ("Balanced") is truly "monitor scaling" in NVIDIA Control Panel terms; the header only labels it "Balanced - Full Screen" and aliases it `NV_SCALING_MONITOR_SCALING`. The NVAPI header also puts the enum's doc comment on `NvAPI_SetViewEx` (deprecated); that `NvAPI_DISP_SetDisplayConfig` honours `details->scaling` identically is not stated.
- Whether `NvAPI_DISP_GetDisplayConfig` fills `details->scaling` on read, and the exact version macros to set (`NV_DISPLAYCONFIG_PATH_INFO_VER*`, `..._ADVANCED_TARGET_INFO_VER*`) were not captured; take them from `nvapi.h` when implementing.
- Admin requirement of `NvAPI_DISP_SetDisplayConfig` and ADLX `SetEnabled` / `SetMode`: undocumented in the sources read.
- Whether AMD GPU scaling `SetEnabled(false)` equals "monitor scaling", and whether ADLX scaling interfaces report `IsSupported=true` on the iGPU "Radeon Graphics" (docs list a digital connection requirement only). Minimum driver version not checked.
- ADL / ADL2 scaling function names (e.g. overscan/scaling calls): not researched.
- The `nvapi_QueryInterface` export name and the NVAPI initialisation flow were taken from memory of the SDK plus `nvapi_interface.h` ids; the export name was not re-verified in this pass.
- Vendor lookup from LUID (D3DKMT/DXGI) and ADLX `IADLXDisplay` to CCD target matching: standard approach, not sourced here.
- Mid-modeset behaviour: `NvAPI_DISP_GetDisplayConfig` documents `NVAPI_DEVICE_BUSY` ("ModeSet has not yet completed"); a scaling change will likely cause a modeset (black flash). Not measured.
