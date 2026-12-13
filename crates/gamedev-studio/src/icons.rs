//! Inline strokes use the same rendering pipeline on every desktop platform.
use gpui::{prelude::*, px, rgb};

#[derive(Clone, Copy)]
pub enum Icon {
    Mark,
    Home,
    Flow,
    Check,
    Stack,
    Pulse,
    Grid,
    Box,
    Ship,
    Folder,
    Setup,
    Sliders,
    Plan,
    Code,
    Sound,
    Map,
    Alert,
    Play,
    Done,
    Clock,
    Spark,
    Down,
    Right,
    Chat,
    Lamp,
}

impl Icon {
    fn path(self) -> &'static str {
        match self {
            Self::Mark => "M2 19 8 5l4 9 4-9 6 14M8 19l1-2m7 2-1-2",
            Self::Home => "M3 10 12 3l9 7v11h-6v-7H9v7H3Z",
            Self::Flow => "M3 3h7v7H3zM14 14h7v7h-7zM6 10v7h8M10 6h8v3",
            Self::Check => "M3 5h18v14H3zM8 12l3 3 5-6",
            Self::Stack => "M2 7l10-5 10 5-10 5zM2 12l10 5 10-5M2 17l10 5 10-5",
            Self::Pulse => "M2 12h5l3-8 4 16 3-8h5",
            Self::Grid => "M3 3h7v7H3zM14 3h7v7h-7zM3 14h7v7H3zM14 14h7v7h-7z",
            Self::Box => "M3 7l9-5 9 5v10l-9 5-9-5zM3 7l9 5 9-5M12 12v10",
            Self::Ship => "M4 13v7h16v-7M12 15V3M7 8l5-5 5 5",
            Self::Folder => "M2 5h7l3 3h10v12H2zM3 11h18",
            Self::Setup => "M8 3h8v4H8zM8 5H4v16h16V5h-4M8 14l3 3 5-6",
            Self::Sliders => "M3 6h4m4 0h10M7 4h4v4H7zM3 17h11m4 0h3M14 15h4v4h-4z",
            Self::Plan => "M4 3h11l5 5v13H4zM14 3v6h6M8 12h7m-7 4h5",
            Self::Code => "M7 7l-5 5 5 5m10-10 5 5-5 5M14 4l-4 16",
            Self::Sound => "M3 10v4m5-9v14m5-17v20m5-15v10m4-7v4",
            Self::Map => "M2 6l7-3 6 3 7-3v15l-7 3-6-3-7 3zM9 3v15m6-12v15",
            Self::Alert => "M2 12a10 10 0 1 0 20 0 10 10 0 1 0-20 0M12 7v6m0 4v.1",
            Self::Play => "M6 3l15 9-15 9z",
            Self::Done => "M3 12l6 6L21 6",
            Self::Clock => "M2 12a10 10 0 1 0 20 0 10 10 0 1 0-20 0M12 6v6l4 2",
            Self::Spark => "M10 3l2 7 7 2-7 3-2 7-3-7-6-3 6-2zM19 2v6m-3-3h6",
            Self::Down => "M5 9l7 7 7-7",
            Self::Right => "M9 5l7 7-7 7",
            Self::Chat => "M3 4h18v13H10l-6 4v-4H3zM8 9h8m-8 4h5",
            Self::Lamp => "M9 21h6M8 17v-2a7 7 0 1 1 8 0v2z",
        }
    }

    pub fn draw(self, color: u32, size: f32) -> impl IntoElement {
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24"><path fill="none" stroke="black" stroke-width="1.85" stroke-linecap="round" stroke-linejoin="round" d="{}"/></svg>"#,
            self.path()
        );
        gpui::svg()
            .data(svg.as_bytes())
            .size(px(size))
            .flex_none()
            .text_color(rgb(color))
    }
}
