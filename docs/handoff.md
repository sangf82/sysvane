# Handoff

Updated 2026-11-22. Language: vi. Đọc file này trước; kiến trúc: `docs/architecture.md`; milestone: `docs/plan.md`; review UI: `docs/ui-review.md`; nghiên cứu scaling GPU: `docs/devices/monitor/gpu-scaling.md`.

## State
Nhánh `main`, tag `v0.0.5`. M5 LCD xong. Phiên này xong: đa GPU (NVML + AMD ADLX, `gpus: Vec<Gpu>`, `PROTOCOL = 6`), review Cooler LCD (1 tầng tab `Theme | Layout | Playback`, `Device.model`), Settings bước 6 (`System` + `open_log_folder`), và vá bảo mật (`install.rs`, `import_background`, `lcd_stage_image`, `open_log_folder`, CSP). Chưa phát hành `v0.0.6`.

## Uncommitted
Giữ nguyên để commit sau khi chủ chạy probe trên máy thật:
- `core/src/modules/monitor/scaling.rs`, `monitor/mod.rs`, `core/src/system/mode.rs`, `core/src/main.rs`, `docs/devices/monitor/gpu-scaling.md`, `.trail/learnings/2026-11-17-displays-becomes-devices-grouped-by-category-sangf82.md`.
- `settings/graft/.cache/`: cache cục bộ do `trail` tạo (không commit).

## Next
1. Chủ chạy `cargo run -p sysvane-core -- --probe-scaling` (tắt `tauri dev` trước), đổi độ phân giải + "Perform scaling on" Display/GPU trong NVIDIA Control Panel, chạy lại. Done khi giá trị NVAPI/CCD đổi theo control panel.
2. Lô ghi GPU scaling (`rust-core` + advisor): setter NVAPI/ADLX qua đếm ngược giữ/hoàn tác ở core, lưu giá trị cũ trước khi ghi; thêm dropdown trong tab Advanced (`wire/` và `desktop/src/wire.ts` cùng lúc).
3. Chủ thử tay trên phần cứng thật: đa GPU (NVIDIA + AMD ADLX), Cooler LCD (tab mới, Upload image khi non-admin/admin), Settings `#system` + nút `Mở` thư mục log, và tab General/Advanced (`extras`).
4. Xem lại phần còn lại của `docs/ui-review.md` (Settings bước 7 nếu còn) hoặc `/release v0.0.6` khi chủ yêu cầu.

## Decisions
- Đa GPU dùng `gpus: Vec<Gpu>` (`PROTOCOL = 6`); AMD nạp `amdadlx64.dll` theo đúng C `*Vtbl` (`IADLXSystemVtbl`, `IADLXGPU*`, `IADLXPerformanceMonitoringServices`), phân biệt iGPU qua `GPUTYPE_INTEGRATED`.
- `import_background` giữ đường dẫn nội bộ nhưng khóa ở core: chỉ ổ đĩa cục bộ (`Prefix::Disk` + `RootDir`, chặn forward/mixed UNC, `..`, NTFS ADS), duyệt từng thư mục cha chống reparse, và khi elevated kiểm tra `AccessCheck` qua `CreateRestrictedToken` (bỏ `S-1-5-32-544` + `DISABLE_MAX_PRIVILEGE`); `install.rs` fail-closed khi elevated nếu thư mục data không trusted.
- `C:\Users\sluon\security-audit-skill\sysvane\run-1\REPORT.md` không tồn tại trên máy; vá bảo mật theo kiểm tra trực tiếp trust boundary và review Gemini 4 Neon.

## Open questions
- Giấy phép SysVane (chưa có `LICENSE`).
- Coi tiến trình Medium cùng user là ranh giới bảo mật (khuyến nghị có); profile gồm độ sáng và carousel (khuyến nghị có).

## Not verified
- `--probe-scaling`, đa GPU (NVML + AMD ADLX) và nhiệt độ trên driver/phần cứng thật.
- Cooler LCD UI mới, Settings `#system` + `open_log_folder`, CSP trong `tauri dev` / bản cài đặt thực tế.
- Từ trước: Identify, kéo splitter, theme sáng, ACL khi core elevated, sleep/resume, bản cài đặt.

## Gotchas
- Build core khi `tauri dev` đang chạy gây `os error 32`; tắt dev trước.
- Trên Windows, `Path::is_absolute()` trả `true` cho `//host/share` hoặc `/\host/share`, và `FILE_FLAG_OPEN_REPARSE_POINT` chỉ chặn link ở file cuối; phải kiểm tra `Prefix::Disk` + `RootDir` + duyệt thư mục cha.
- `trail check` báo 4 conflict pre-existing ở `main.rs`, `monitor/mod.rs`, `profile.rs`, `vcp.rs` từ các commit trước.
