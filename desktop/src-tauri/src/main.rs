// Debug builds too: started from the tray or by a tool, they would open a terminal window.
#![windows_subsystem = "windows"]

fn main() {
    sysvane_ui::run();
}
