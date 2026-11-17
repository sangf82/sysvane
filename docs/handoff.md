# Handoff

Updated 2026-11-17. Language: vi. Đọc file này trước; cây thư mục và quy tắc: `docs/architecture.md`; milestone: `docs/plan.md`; kết quả review UI: `docs/ui-review.md`; giao thức LCD: `docs/devices/lcd/protocol.md`.

## State
Nhánh `main`, tag `v0.0.5`, 4 commit chưa push (M5 LCD là `5dee092`). M5 đã test (117 core + 3 wire, clippy debug/release, `npm run build`) và commit; bỏ qua code-review theo ý chủ. Phiên này làm đợt review UI/UX từng màn: Overview, Performance, sidebar, Settings xong và chủ chấp nhận; Displays mới làm bước 1-2, chủ chưa ưng về trải nghiệm. Chủ chưa muốn phát hành `v0.0.6`.

## Uncommitted (chỉ UI, chưa ai nhìn bằng mắt trừ phần chủ đã thử tay; `npm run build` đạt; chưa commit)
- Displays: `Displays.tsx` (grid thiết bị chia nhóm Monitors/Cooler, list lớp 2 kéo đổi độ rộng, Identify), `Lcd.tsx` (`lcdState`), `glyphs.tsx`.
- Identify kiểu Windows: `src-tauri/src/{window,lib}.rs`, `Identify.tsx`, `main.tsx`, `host.ts`.
- Shell: `App.tsx` (sidebar collapse/resize), `Splitter.tsx`, `styles.css` (`--page-max` 1360 px căn giữa).
- Overview/Performance: `Overview.tsx`, `charts.tsx`, `styles.css`.
- Settings: `Settings.tsx`, `Switch.tsx`, `Dropdown.tsx`, `i18n.ts`.
- Docs: `docs/ui-review.md`, learning `displays-page-opens-on-a-grid`.
Gợi ý commit tách nhóm: Displays, shell và sidebar, Overview và Performance, Settings. Chạy `trail check` trước; hỏi chủ.

## Next
1. Làm kĩ Displays (phiên mới, theo `docs/ui-review.md` mục Displays): hỏi chủ chỗ chưa ưng trước, thử tay trang bằng bản mới, rồi bước 3 (LCD một tầng tab Theme | Layout | Playback) và bước 4 (panel monitor: Profiles, Picture, Colour DDC và GPU xếp chồng, Display). Mỗi bước một lô, `verify` sau mỗi lô. Done khi chủ thử tay và ưng.
2. Thêm `model` vào wire cho LCD (tên thật thay nhãn cố định "Levita Vision"): `wire/` + `desktop/src/wire.ts` cùng lúc (agent `rust-core`).
3. Settings bước 6: trường trạng thái core (admin, phiên bản core, PawnIO, đường dẫn log) rồi thêm lại nhóm System (đã bỏ vì chỉ là chỗ trống).
4. Tồn từ trước: terminal admin `cargo test -p sysvane-core trust`; sửa rẻ theo báo cáo kiểm toán `C:\Users\sluon\security-audit-skill\sysvane\run-1\REPORT.md` (lọc `gpu_file` từ EDID, thư mục tạm trong cây khóa, hạ quyền UI do tray mở, `SetDefaultDllDirectories`).

## Decisions
- Displays: trang đầu là lưới thiết bị chia Monitors và Cooler (USB); mở một thiết bị thì hiện list dọc lớp 2 cạnh màn chính; một thiết bị thì bỏ qua lưới. Lý do: người dùng không phân biệt được monitor và LCD (learning đã lưu).
- Collapse chỉ ở sidebar chính (kéo đổi độ rộng, độ rộng và trạng thái lưu ở localStorage); list thiết bị chỉ kéo đổi độ rộng. Sidebar hai trạng thái dùng chung một bộ quy tắc (mục 37 px, icon x = 18).
- Identify hiện số lên đúng màn hình (cửa sổ Tauri nhỏ, 2 s) thay vì nháy màu; lệnh `identify` ở core và `wire.ts` còn nhưng không dùng (có thể xóa).
- Settings: một cột cuộn có danh sách neo, About chỉ giới thiệu và link GitHub, PawnIO thành chú thích nhỏ (plan M1 bắt buộc thông báo LGPL trong About); nhóm Advanced (Test device) chỉ hiện ở bản debug.
- Nội dung trang giới hạn 1360 px và căn giữa; Performance dùng `.perf` đặt `absolute inset:0`.

## Open questions
- Giấy phép của SysVane: repo chưa có LICENSE; hàng GitHub chưa nêu tên giấy phép.
- Chủ chưa ưng điều gì ở Displays (bố cục, luồng, hay chi tiết)? Hỏi trước khi làm bước 3 và 4.
- Còn từ trước: coi tiến trình Medium cùng user là ranh giới bảo mật (khuyến nghị có); profile gồm độ sáng và carousel (khuyến nghị có); nút "Làm mới màn hình" (để sau).

## Not verified
- Hầu hết thay đổi UI chưa quan sát trên màn hình thật: Identify đặt đúng màn (cần `monitor.name()` = `\\.\DISPLAYN`), kéo splitter, sidebar thu gọn và theme sáng, link GitHub có mở trong WebView không (shell chưa có plugin mở link), độ tương phản `--primary-deep` làm màu link, dòng đầu Disks khi hẹp, chiều cao thẻ Overview khi cửa sổ thấp.
- Màn Cooler LCD và Display 2 chưa chụp được (review headless không đổi được thiết bị đang chọn).
- Còn từ trước: khóa ACL khi core elevated, sleep/resume, rút cắm lại, GIF nền lâu dài, bản cài; 14 hướng kiểm toán chưa chạy.

## Gotchas
- `agent-desktop` không thể chuyển thiết bị trong Displays (click headless) và không chụp được khi cửa sổ thu nhỏ; chủ mở app, agent chỉ snapshot, không tự khởi động app.
- Tên class dễ trùng: `.settings` (lưới trang Settings) từng đè lên nút Settings của sidebar (nay là `nav-settings`); `.dlist` từng định nghĩa hai lần (nay Overview dùng `.odisks`).
- `.perf` cần `position:absolute` vì `.content` không có chiều cao xác định (`height:100%` không giãn).
- `tauri dev` chạy core thật: không build core khi dev đang chạy (os error 32). `TRCCAppStartup` còn `Ready` và `lcd.toml` đang `enabled = true`: TRCC và SysVane có thể giành tản lúc đăng nhập.
- `trail note`: mỗi phiên một file learning; Edit cần Read lại file sau khi hook format sửa.
