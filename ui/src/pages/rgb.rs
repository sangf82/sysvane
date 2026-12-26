use crate::store::Store;
use gpui_kit::*;

pub fn build(_store: Entity<Store>, _window: &mut Window, cx: &mut App) -> AnyView {
    super::placeholder("RGB lighting", cx)
}
