use super::*;
use crate::app::code_health::source::{excerpt, Line};
use crate::widgets::button;
use std::time::{Duration, SystemTime};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::app::editor) struct Location {
    path: String,
    line: usize,
    observed: SystemTime,
}

pub(super) struct Preview {
    index: usize,
    request: Arc<()>,
    excerpt: Option<Result<Vec<Line>, &'static str>>,
}

impl Location {
    pub(in crate::app::editor) fn from_console(
        message: &str,
        stack: &str,
        utc_ms: u64,
    ) -> Option<Self> {
        let observed = SystemTime::UNIX_EPOCH.checked_add(Duration::from_millis(utc_ms))?;
        let compiler = message.lines().next().and_then(|line| {
            let (coordinates, _) = line.split_once("):")?;
            let (path, numbers) = coordinates.rsplit_once('(')?;
            let (line, _) = numbers.split_once(',')?;
            project_location(path, line, observed)
        });
        compiler.or_else(|| {
            stack
                .lines()
                .chain(message.lines())
                .take(100)
                .find_map(|line| {
                    let (_, at) = line.trim_end().strip_suffix(')')?.rsplit_once("(at ")?;
                    let (path, line) = at.rsplit_once(':')?;
                    project_location(path, line, observed)
                })
        })
    }
}

fn project_location(path: &str, line: &str, observed: SystemTime) -> Option<Location> {
    if path.len() > 1024 || path.chars().any(char::is_control) || path.contains(':') {
        return None;
    }
    let path = path.replace('\\', "/");
    let (folder, _) = path.split_once('/')?;
    if !matches!(folder, "Assets" | "Packages")
        || path.split('/').any(|part| matches!(part, "" | "." | ".."))
        || !path.to_ascii_lowercase().ends_with(".cs")
    {
        return None;
    }
    let line = line.parse().ok().filter(|line| *line > 0)?;
    Some(Location {
        path,
        line,
        observed,
    })
}

impl Editor {
    pub(super) fn console_source_row(
        &self,
        index: usize,
        location: &Location,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        let preview = self
            .search
            .source
            .as_ref()
            .filter(|preview| preview.index == index);
        let location = location.clone();
        let mut block = col().gap_1().px_3().py_2().bg(rgb(0x14171c));
        let name = format!("{}:{}", location.path, location.line);
        block = block.child(
            button(("console-source", index), format!("View {name}"), ACCENT).on_click(
                cx.listener(move |app, _, _, cx| app.read_console_source(index, &location, cx)),
            ),
        );
        match preview.map(|preview| &preview.excerpt) {
            None => block,
            Some(None) => block.child(label("Reading project source…")),
            Some(Some(Err(error))) => block.child(label(*error).text_color(rgb(WARN))),
            Some(Some(Ok(lines))) => {
                let active = self.console_sources[index]
                    .as_ref()
                    .map(|location| location.line);
                let mut excerpt = col().w_full().font_family(MONO).text_xs();
                for line in lines {
                    let highlighted = Some(line.number) == active;
                    excerpt = excerpt.child(
                        row()
                            .gap_2()
                            .px_2()
                            .when(highlighted, |row| row.bg(rgb(0x253f71)))
                            .child(label(format!("{:>5}", line.number)).flex_none())
                            .child(div().min_w_0().truncate().child(line.text.clone())),
                    );
                }
                block.child(excerpt)
            }
        }
    }
}

impl StudioApp {
    fn read_console_source(&mut self, index: usize, location: &Location, cx: &mut Context<Self>) {
        let Some(studio) = self.backend.studio() else {
            return;
        };
        let editor = &mut self.editor;
        if editor.lower != Panel::Console
            || editor.search.detail != Some(index)
            || editor.console_sources.get(index).and_then(Option::as_ref) != Some(location)
            || editor
                .link
                .as_ref()
                .is_none_or(|link| link.root != studio.paths.root)
        {
            return;
        }
        let request = Arc::new(());
        editor.search.source = Some(Preview {
            index,
            request: request.clone(),
            excerpt: None,
        });
        let owner = Arc::downgrade(&studio);
        let root = studio.paths.root.clone();
        let location = location.clone();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move {
                excerpt(&root, &location.path, location.line, location.observed,
                    "Source changed after this Console message. Reproduce the diagnostic to locate the current line.")
            }).await;
            let _ = this.update(cx, |app, cx| {
                if !app.backend.studio().is_some_and(|studio| owner.ptr_eq(&Arc::downgrade(&studio)))
                    || app.editor.lower != Panel::Console || app.editor.search.detail != Some(index)
                {
                    return;
                }
                let Some(preview) = app.editor.search.source.as_mut()
                    .filter(|preview| Arc::ptr_eq(&preview.request, &request)) else { return };
                preview.excerpt = Some(result);
                cx.notify();
            });
        }).detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn console_resolves_compiler_and_stack_lines_only_beneath_project_source_folders() {
        let fixture = |message, stack| Location::from_console(message, stack, 1);
        let compilation = fixture(
            "Assets/Bits (Local)/Beacon.cs(42,8): error CS1002: ; expected",
            "",
        )
        .unwrap();
        assert_eq!(
            (compilation.path.as_str(), compilation.line),
            ("Assets/Bits (Local)/Beacon.cs", 42)
        );
        let runtime = fixture(
            "Beacon was not assigned",
            "UnityEditor.Loop()\nGame.Beacon:Start() (at Packages\\local.example\\Beacon.cs:26)",
        )
        .unwrap();
        assert_eq!(
            (runtime.path.as_str(), runtime.line),
            ("Packages/local.example/Beacon.cs", 26)
        );
        for suspect in [
            "Assets/../Secrets.cs",
            "Assets//Beacon.cs",
            "/Assets/Beacon.cs",
            "C:/Assets/Beacon.cs",
            "Library/Cache.cs",
        ] {
            assert!(Location::from_console("", &format!("Frame() (at {suspect}:9)"), 1).is_none());
        }
        assert!(fixture("", "Frame() (at Assets/Beacon.cs:0)").is_none());
    }
}
