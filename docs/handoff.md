# Handoff

Updated 2026-12-26. Language: vi. Đọc file này trước; kiến trúc: `docs/architecture.md`; tác động khi sửa: `map/AGENTS.md`; milestone: `docs/plan.md`; thiết bị: `docs/devices/`.

## State
`main` đã push (CLI merge ở `da4aa8e`), tag `v0.0.6`. M0–M5 xong; M6 RGB xong code, chờ test thật; M7 Fan chỉ đọc, driver đang tắt (`ENABLED = false`, `core/src/modules/fan/asus.rs:29`). UI GPUI (`ui/`) đã có mọi trang; tray, installer và updater vẫn dùng bản Tauri.
Đang test core trên máy thật bằng CLI `sysvane` (`cli/`: `start`, `status`, `watch`, `scan`, `set`), từng phần một. Đã đạt: cảm biến (chủ dự án xác nhận khớp), pin Azoth/Keris/Arctis, độ sáng và `display_mode` tự trả lại sau 15 giây trên `monitor:0`.

## Uncommitted
- Không có.

## Next
1. **Xong phần màn hình**: `sysvane start`, rồi `sysvane set monitor:0 identify true`; `contrast 40` rồi `50`; `gpu_brightness 40` rồi `gpu_reset true`. Xong khi chủ dự án nhìn thấy đúng và giá trị đã trả về 50.
2. **LCD**: tắt hẳn TRCC trước, rồi `sysvane set lcd enable true`, đổi `profile` (Dark/Aurora/Mono), `brightness`, `carousel`, rút/cắm USB. Xong khi hình đúng và tự nối lại.
3. **RGB (chốt M6)**: `sysvane set rgb take_control true`, `sysvane scan rgb`, `sysvane set rgb rgb_all "static,3ECF8E,100"`, từng mode trên RAM Corsair, sleep, rồi `take_control false`. Xong khi màu đúng và service ASUS chạy lại.
4. **Review driver quạt** theo `docs/devices/fan/safety-review.md`, rồi hỏi chủ dự án có bật `ENABLED` không; đối chiếu RPM với HWiNFO.
5. **GPUI thay Tauri**, chỉ làm trang của phần đã test ổn: còn flyout, icon tiến trình, tray, installer, updater. Dòng "To do" mục GPUI trong `docs/plan.md` đã cũ, sửa cùng lúc.

## Decisions
- Test và sửa core qua CLI trước, UI làm sau theo từng phần, để build nhanh và tách lỗi core khỏi lỗi UI. Tạm dừng thêm tính năng GPUI.
- Plugin LSP `rust-analyzer` bị tắt trong `.claude/settings.local.json` (không vào git) vì ăn 4,5 GB RAM.
- Mã D-n trong code: D-7 cho dùng code GPL-3.0 cho ROG Omni; D-8 cấm ghi tốc độ quạt; D-20 chỉ đọc quạt khi trang Fan đang mở (D-1, D-2 ở `docs/plan.md`).

## Open questions
- **Dọn dẹp**: gỡ các hook `.trail/` trong `.claude/settings.local.json` không (khuyến nghị có, thư mục đó không còn)?
- **RGB**: **Apply** có tự bật Lighting không (khuyến nghị có); có giữ 3 service ASUS phụ (`AsusCertService`, `AsusFanControlService`, `ROG Live Service`) không?
- **Fan**: kênh 4 (1491 RPM) là header nào; chốt sàn (tạm: Pump 60%, CPU 20%, khẩn cấp 85°C/75°C); chỉ đọc RPM hay làm cả PWM?
- **Chung**: giữ ranh giới bảo mật với tiến trình Medium cùng user (khuyến nghị có); flyout Devices chỉ xem hay có điều khiển?

## Not verified
- LCD, RGB, sleep/resume và `--probe-scaling` chưa test thật trong phiên này; quạt chưa đọc qua driver trong app; `sysvane start` khi bấm **No** ở UAC. Test tự động trên `da4aa8e`: 442 qua, 6 bỏ qua.

## Gotchas
- Quit core ở tray trước khi build lại (Windows khóa exe). `sysvane` là `~/.cargo/bin/sysvane.cmd`, trỏ tới `target/debug/sysvane.exe` của `main`; `start` mở `sysvane-core.exe` cùng thư mục.
- `monitor:0` là Display 2, `monitor:1` là Display 1 (thứ tự có thể đổi sau khi quét). Giá trị có dấu phẩy phải để trong nháy. Chưa có lệnh xóa profile màn hình.
- Đèn đang bị `ArmouryCrateService`, `CorsairDeviceControlService`, `LightingService` và Dynamic Lighting giữ. OpenRGB in lỗi ra `stdout` nhưng vẫn `exit(0)`. Cổng Addressable mặc định 0 LED; RAM Corsair phải dùng `Direct`, `Custom` bị rớt CRC.
- LCD kẹt firmware: `Disable-PnpDevice`/`Enable-PnpDevice` trên `USB\VID_87AD&PID_70DB\1F33171919200003`.
- Không ghi Super I/O: `WinRing0x64.sys`, `CtiAIo64.sys`, `AsIO3.sys` từng thấy chạy. Kill `tools/fan-probe.ps1 -Unlock` giữa chừng có thể để khóa mở tới khi tắt máy.
- Build NSIS không có signing key: `--config '{\"bundle\":{\"createUpdaterArtifacts\":false}}'`.
