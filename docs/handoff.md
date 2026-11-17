# Handoff

Updated 2026-11-17. Language: vi. Đọc file này trước; cây thư mục và quy tắc: `docs/architecture.md`; milestone: `docs/plan.md`; giao thức LCD: `docs/devices/lcd/protocol.md`.

## State
Nhánh `main`, tag `v0.0.5`, 3 commit chưa push (`be58408`, `c3a6d1f`, `b40839c`). M5 (LCD Levita Vision) xong về chức năng và đã đóng trong `docs/plan.md`; chưa commit, chưa `code-review`. Lần chạy cuối: 117 test core + 3 wire đạt, clippy debug/release sạch, `npm run build` đạt. Chủ chưa muốn phát hành `v0.0.6`.

## Uncommitted (sẵn sàng review rồi commit; trail check báo 2 xung đột giả, ghi lý do vào commit)
- LCD core: `core/src/modules/lcd/` (frame guard, usb, theme, render, display, jpegcheck), `modules/{devices,config,mod}.rs`, `main.rs`, `core/Cargo.toml`.
- Khóa cây dữ liệu: `core/src/system/trust.rs` (thay `lcd/secure.rs`), `system/log.rs`, `system/mod.rs`, `config::write_atomic`.
- Wire: `ControlId::ImportBackground`, `MoveCard` nhận `card,x,y[,size]`; `wire/`, `desktop/src/wire.ts`.
- UI: `Lcd.tsx` (Edit layout/Apply/Reset/Done, tab Theme gồm Background và Overlay), `BgEditor.tsx` (căn ảnh png/jpg), `Slider.tsx`, `Displays.tsx`, `src-tauri/src/{lcd,lib}.rs` (+ `tauri-plugin-dialog`), `i18n.ts`, `styles.css`, `host.ts`.
- Docs/khác: `docs/devices/lcd/`, `docs/plan.md`, `.gitignore`, `skills-lock.json`, 3 learning mới + 1 learning preload sửa.

## Next
1. `code-review` mức medium trên diff M5 (hỏi chủ mức nào; max/ultra chỉ khi chủ nói). Gọi advisor vì có ghi ra tản. Done khi hết lỗi nghiêm trọng.
2. Terminal admin: `cargo test -p sysvane-core trust` (phần khóa ACL khi elevated chưa từng chạy).
3. Hỏi chủ rồi commit; không push, không `/release` nếu chủ không bảo.
4. Báo cáo kiểm toán bảo mật nằm ngoài repo: `C:\Users\sluon\security-audit-skill\sysvane\run-1\REPORT.md` (14 hướng `needs_validation`, 0 xác nhận, chạy không có sandbox). Sửa rẻ trước: lọc khóa `gpu_file` từ EDID (`monitor/mod.rs`), `install::register` và `tray::export_diagnostics` dùng thư mục tạm trong cây khóa với `create_new`, hạ quyền UI do tray mở (`tray.rs::launch_ui`), `SetDefaultDllDirectories` cho worker.
5. Sau đó: theme dựng sẵn mới (chủ làm sau), thử tay UI, nợ UI cũ (`styles.css` thumb 14 px, ô số ~22 px, `.problem`).

## Decisions
- Sửa thẻ chỉ gom trong UI, bấm Apply mới gửi; bản xem trước là một JPEG 800x720 gồm hai nửa (có thẻ trên, không thẻ dưới) và chế độ Edit hiện nửa dưới với từng thẻ là mảnh ảnh cắt từ nửa trên; core vẽ preview tối đa 5 lần/giây, UI hỏi mỗi 200 ms.
- Upload ảnh nền: hộp thoại hệ thống, png/jpg qua `BgEditor` rồi core nhập đường dẫn ảnh tạm (`import_background`), GIF gửi nguyên. Thay quyết định cũ "core không đọc đường dẫn UI gửi" (đã ghi trong learning).
- Dư ảnh trên tản là lưu ảnh của tấm màn hình, không phải lỗi gửi (bằng chứng ở `docs/devices/lcd/protocol.md`); chủ dùng nền tối. Chưa làm nút "Làm mới màn hình" (cần advisor, ghi ra phần cứng).
- Lõi elevated khóa cả `%ProgramData%\SysVane` (config, logs, lcd, themes): khóa lại thư mục cũ bằng handle, không lan xuống con, từ chối liên kết và thư mục không thuộc SYSTEM/Administrators; lỗi khóa thì không ghi gì và LCD tắt.

## Open questions
- Có coi "tiến trình Medium cùng user tấn công core elevated" là ranh giới bảo mật không? Quyết định mục 4 ở Next: khuyến nghị có, sửa các mục rẻ.
- Profile có nên gồm độ sáng và carousel? Khuyến nghị: có (đổi ở core).
- Có làm nút "Làm mới màn hình" không? Khuyến nghị: để sau, GIF màu đơn sắc đã thử chỉ giảm nhẹ vết.

## Not verified
- Trên máy chủ sau lần sửa cuối: preview 800x360 và 200 ms, Edit/Apply, trình căn ảnh, Upload (cần build core mới; core cũ báo `a move is "card,x,y"`).
- Khóa ACL khi core chạy elevated; sleep/resume; rút cắm lại; GIF nền lâu dài; bản cài (Restart as administrator, pill Update, trình gỡ cài đặt).
- 14 hướng kiểm toán đều chưa chạy thật (cần VM; xem `NEEDS-VALIDATION.md`).

## Gotchas
- `tauri dev` chạy core thật: không bật Enable, không build core khi dev đang chạy (os error 32); core cũ còn chạy thì UI báo lỗi lạ.
- Lõi elevated từ chối thư mục `C:\ProgramData\SysVane` do lần chạy dev (không elevated) tạo: xóa một lần (sao lưu `lcd\themes`), lõi tạo lại.
- Tác vụ `TRCCAppStartup` còn `Ready` và `lcd.toml` đang `enabled = true`: lúc đăng nhập TRCC và SysVane có thể giành tản.
- Bộ kiểm định của skill `security-audit` không chạy trên Node Windows (thiếu `O_NOFOLLOW`): chạy trong WSL (`val.sh` ở thư mục chạy kiểm toán).
- `trail note` cần nêu file hoặc hàm trong repo; mỗi phiên chỉ một file learning (các note sau gộp vào đó).
- Công cụ Edit cần Read lại file sau khi hook format sửa; `sed` theo số dòng từng làm mất một dòng test.
