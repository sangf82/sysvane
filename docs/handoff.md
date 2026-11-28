# Handoff

Updated 2026-11-28. Language: vi. Đọc file này trước; kiến trúc: `docs/architecture.md`; milestone: `docs/plan.md`; review UI: `docs/ui-review.md`; nghiên cứu scaling GPU: `docs/devices/monitor/gpu-scaling.md`; nghiên cứu RGB: `docs/devices/rgb/research.md`.

## State
Nhánh `main`, tag `v0.0.5`. M5 LCD xong; M6 RGB mới có nghiên cứu (`docs/devices/rgb/research.md`), chưa có code RGB. Phiên 2026-11-28 sửa UI/UX và lỗi, đã commit (xem `git log`): flyout tray thành 3 tab System/Graphics/Devices (nút Open dashboard ghim đáy, Esc đóng, thanh cuộn ẩn, ghi chú thiếu admin/PawnIO); bấm tray khi UI đang mở thì đưa cửa sổ lên (trước đó bị bỏ qua); `restart_core_elevated` chạy `async` nên UI không đứng sau UAC; Overview/Performance xử lý 2 GPU (nhãn Discrete/Integrated, GPU chia 3 cột, ẩn "0 B of 0 B"); ẩn công suất GPU tích hợp (ADLX báo 130 W lúc rảnh). Kiểm thử: fmt, clippy (debug + release), 132 + 3 test, `tsc`, `npm run build` đều qua. Chưa phát hành `v0.0.6`.

## Uncommitted
- `settings/graft/.cache/`: cache cục bộ do `trail` tạo (không commit).

## Next
1. **Kiểm tra thực tế ngày mai — M6 RGB (`docs/devices/rgb/research.md`)**: tạm dừng `ArmouryCrateService`, `LightingService`, `CorsairDeviceControlService`, `SONiXDDRService` (và thử tắt Windows Dynamic Lighting nếu cần), chạy OpenRGB 1.0+ kiểm tra khả năng nhận đủ `0B05:19AF` (TUF B850M + 3 ARGB Gen2), 2 thanh `CMH32GX5M2E6000Z36` (qua AMD SMBus `1022:790B` + PawnIO), và `ROG Azoth` / `Keris II Ace` qua `0B05:1ACE`.
2. **Kiểm tra thực tế — GPU scaling probe**: tắt `tauri dev`, chạy `cargo run -p sysvane-core -- --probe-scaling`, đổi độ phân giải + "Perform scaling on" trong NVIDIA Control Panel rồi chạy lại để xác minh NVAPI/CCD đổi theo.
3. Thử tay trên phần cứng thật: đa GPU (NVML + ADLX), Cooler LCD UI mới + Upload image, Settings `#system` + nút `Mở` thư mục log, và tab General/Advanced (`extras`).
4. Sau khi chốt kết quả bước 1–2: quyết định backend M6 RGB (out-of-process OpenRGB CLI/SDK vs `LampArray 0x59/0x01` thuần Rust) và làm lô ghi GPU scaling (`rust-core` + advisor).

## Decisions
- M6 RGB ưu tiên hướng tách tiến trình `openrgb.exe` (`--noautoconnect --profile` / SDK v6 port 6742) để giữ ranh giới GPL-2.0 và 0 MB RAM nền nếu OpenRGB 1.0+ nhận đủ 4 nhóm thiết bị; chỉ viết HID `LampArray 0x59/0x01` thuần Rust cho `0B05:1ACE&MI_04` nếu OpenRGB sót thiết bị ngoại vi.
- Tuyệt đối không đụng bus RGB khi `LightingService`, `ArmouryCrateService`, `CorsairDeviceControlService`, `SONiXDDRService` hoặc Windows Dynamic Lighting đang giữ thiết bị (nguy cơ treo Aura USB / SMBus `NACK`).

## Open questions
- Giấy phép SysVane (chưa có `LICENSE`); coi tiến trình Medium cùng user là ranh giới bảo mật (khuyến nghị có); profile màn hình/LCD có gộp độ sáng và carousel không (khuyến nghị có).

## Not verified
- OpenRGB 1.0+ trên `TUF B850M 0B05:19AF`, `CMH32GX5M2E6000Z36` (qua `PawnIOLib.dll` đang cài), `0B05:1ACE` (`Azoth`/`Keris II Ace`); độ giữ màu qua `S3` sleep của BIOS `Stealth Mode` / Corsair `Device Memory Mode`.
- `--probe-scaling`, đa GPU/nhiệt độ ADLX thật, Cooler LCD UI mới, Settings `#system`, CSP trên `tauri dev` / bản cài đặt.

## Gotchas
- `0B05:19AF` chỉ có HID `FF72:00A1` + WinUSB `MI_00` (không có LampArray `0x59`); `0B05:1ACE` có sẵn `MI_04` LampArray `0x59/0x01`, nhưng khi `AmbientLightingEnabled = 1` Windows sẽ giữ quyền ưu tiên.
- `C:\Users\sluon\security-audit-skill\sysvane\run-1\REPORT.md` không tồn tại trên máy; vá bảo mật trước đó rút từ kiểm tra trực tiếp trust boundary.
- `trail check` báo 4 conflict ở `main.rs:97`, `monitor/mod.rs:219`, `profile.rs:260`, `vcp.rs:423`. Đã kiểm tra 2026-11-28: đều là dương tính giả, các dòng đó không nằm trong diff chưa commit (diff chỉ thêm `--probe-scaling` và `pub mod scaling`; `profile.rs`, `vcp.rs` không đổi). Khi commit, ghi lý do này vào message.
