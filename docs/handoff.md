# Handoff

Updated 2026-12-21. Language: vi. Đọc file này trước; kiến trúc: `docs/architecture.md`; milestone: `docs/plan.md`; RGB: `docs/devices/rgb/research.md`, `docs/devices/rgb/design.md`; Fan: `docs/devices/fan/research.md`, `docs/devices/fan/safety-review.md`.

## State
Nhánh `main`, tag mới nhất `v0.0.6`, chưa push lên `origin/main` (có `265917e` M6 RGB nền, `59dbde9` M7 Fan Phase 2A, commit M6 RGB wire v9 + LCD reconnect + sửa lỗi review, và merge `origin/chore/add-mit-license` thêm MIT `LICENSE`). M0–M5 xong; M6 RGB (Take control/Restore, 3 tab All/Per-device/Profile, tự cài OpenRGB 1.1 + PawnIO trong NSIS, animation Apply, ẩn chọn màu cho mode không màu, kiểm tra `first_cli_error` khi quét) và sửa LCD tự reconnect 3 lần + `WinUsb_ResetPipe` + `just_recovered` đã được commit; `fmt`, `clippy --all-targets -D warnings`, 210+3 test, `tsc && vite build` đều xanh.
- **Cập nhật kế hoạch (2026-12-01):** `docs/plan.md` và `PRODUCT.md` đã chuyển sang lộ trình **Armoury Crate Hardware & Control Parity** (giữ M0–M6, mở rộng M6.5–M11) theo quy trình parity từng đơn vị của `rust-anything` (`record` -> `front-door`/`TakeControl` -> `diff`/`gate` -> `lift`), kèm kiểm kê service/port Armoury Crate thực tế trên máy.

## Uncommitted
- `AGENTS.md` (block `<!-- pane-agent-context:start -->` do Pane thêm), `CLAUDE.md` (đang bị xóa trong working tree) và `crate/` (untracked prototype ngoài repo) được giữ nguyên, chưa commit.

## Next
1. **Xác nhận cuối M6 RGB trên phần cứng thật**: build lại installer (`target/` đã dọn sạch trước đó) và kiểm tra RAM Corsair DDR5 (`Direct`), mọi màu/mode ở `All devices` + `Per device`, giữ màu sau S3 sleep và nút **Restore**.
2. **M7 Fan — khảo sát chỉ-đọc & chốt ngưỡng** (`docs/devices/fan/research.md` §5, `safety-review.md` §7): mở HWiNFO xác nhận Super I/O (`NCT6701D`?) và sơ đồ header (nhất là AIO Pump), kiểm tra driver xung đột (`WinRing0x64.sys`/`CtiAIo64.sys`/`AsIO3.sys`); xong khi chốt dừng ở đọc RPM (Phase 2B) hay làm PWM (Phase 3).
3. **GPU scaling & ADLX iGPU power** (`docs/devices/monitor/gpu-scaling.md`): chạy `cargo run -p sysvane-core -- --probe-scaling` trước/sau đổi NVIDIA Control Panel; log thêm board power iGPU AMD trước khi hiện lại công suất iGPU.
4. **Dọn branch cũ & push** (khi chủ dự án đồng ý): xác nhận xóa các branch đã gộp/cũ (`t3/*`, `ao/*`, `backup/pre-rewrite`), `git worktree prune`, quyết định `AGENTS.md`/`CLAUDE.md`/`crate/`, và push `main`.

## Decisions
- Subagent Claude: chỉ dùng `claude-haiku-5-5` với `effort: medium` (không dùng `high` hay Sonnet/Opus).
- M6 RGB: ưu tiên mode solid `Static > Direct > Custom` (main ASUS dùng `Static`, RAM Corsair DDR5 & ROG OMNI dùng `Direct`); scale màu hex theo `%` độ sáng kèm `--brightness 100` vì các mode này không có `MODE_FLAG_HAS_BRIGHTNESS`; chế độ không màu (`Rainbow`, `Spectrum Cycle`, `Autonomous`…) bỏ `--color`.
- M6 RGB auto-init ARGB: khi `--list-detailed` thấy zone `"Addressable"` có 0 LED, chạy 1 lệnh `--size 32` để OpenRGB lưu `Configuration.json`; không đụng zone đã có LED.
- LCD: `RECONNECT = 4s` (>3s im lặng để firmware `87AD:70DB` tự thoát khung dở) + 3 lần thử âm thầm; lỗi từ chối an toàn (PM 32/50) vẫn báo ngay, không retry.
- M7 Fan: giữ nguyên lõi an toàn `SafeDuty` chưa nối `wire/`/`desktop/` cho tới khi xác nhận phần cứng thật.

## Open questions
- **RGB**: bản build `Direct` mới nhất đã đổi màu RAM và đủ mọi màu chưa; có muốn bấm **Apply** tự bật luôn công tắc Lighting không (khuyến nghị có); 3 service ASUS phụ (`AsusCertService`, `AsusFanControlService`, `ROG Live Service`) giữ nguyên không chặn?
- **Fan**: AIO Pump cắm header nào; chốt sàn cứng (tạm: Pump 60%, CPU 20%, emergency 85°C/75°C); chỉ đọc RPM hay cần PWM theo GPU.
- **Chung**: giữ ranh giới bảo mật với tiến trình Medium cùng user (khuyến nghị có); flyout Devices chỉ xem hay có điều khiển. (`LICENSE` đã chọn MIT qua nhánh `origin/chore/add-mit-license`.)

## Not verified
- Phản hồi trực tiếp của người dùng sau bản build RAM `Direct` cuối cùng (log `15:07–15:08Z` chạy sạch `Direct`/`Static`/`Breathing`/`Rainbow` không lỗi, nhưng chưa xác nhận bằng mắt).
- `ROG OMNI RECEIVER` khi thiết bị không dây đang thức (lúc quét `LEDs:` rỗng), RGB giữ màu qua S3 sleep, và nút **Restore** sau phiên mới.
- Super I/O thật (`NCT6701D`?), `--probe-scaling`, `trail check` (`trail` không có trên PATH của shell này).

## Gotchas
- OpenRGB 1.1: `--list-devices` không in `Modes:` (phải dùng `--list-detailed`); CLI in lỗi `Error:`/`Wrong number of colors` ra `stdout` nhưng vẫn trả `exit(0)`; chạy `openrgb.exe` không quyền Admin sẽ abort vì PawnIO.
- Phần cứng máy test: main ASUS B850M (`0B05:19AF`) mặc định 3 cổng Addressable có `0 LED` và bỏ qua `SetMode` cho tới khi resize; RAM Corsair DDR5 dùng `Custom` bị rớt CRC trên AMD PIIX4 SMBus (dùng `Direct`); `C:\ProgramData\SysVane` từng thuộc user thường (đã `takeown /A /R`).
- LCD `87AD:70DB`: nếu `sysvane-core` bị kill ngang giữa khung hình mà `WinUsb_ResetPipe` + 4s im lặng vẫn kẹt firmware thì reset cứng qua `Disable-PnpDevice`/`Enable-PnpDevice` trên `USB\VID_87AD&PID_70DB\1F33171919200003`.
- Driver `WinRing0x64.sys`, `CtiAIo64.sys`, `AsIO3.sys`, `HWiNFO_204` từng thấy đang chạy — tuyệt đối không ghi Super I/O khi còn xung đột; PowerShell 5.1 không hỗ trợ `&&`; build NSIS local không có signing key dùng `--config '{\"bundle\":{\"createUpdaterArtifacts\":false}}'`.
