use crate::console::{Action, View};
use ratatui::{
    prelude::*,
    widgets::{Block, BorderType, Borders, Paragraph, Wrap},
};

const GREEN: Color = Color::Rgb(166, 227, 161);
const CYAN: Color = Color::Rgb(137, 180, 250);
const STATUS: Color = Color::Rgb(30, 30, 46);
const TEXT: Color = Color::Rgb(205, 214, 244);
// Binary mask from pixel-art.png, centered without smoothing or intermediate grays.
const LOGO: &[u8; 1444] = include_bytes!("logo.mask");

pub type Targets = Vec<(Rect, Action)>;
pub fn hit(targets: &Targets, x: u16, y: u16) -> Option<Action> {
    targets
        .iter()
        .rev()
        .find(|(r, _)| r.contains(Position::new(x, y)))
        .map(|(_, a)| a.clone())
}
fn block(title: &str) -> Block<'_> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Color::Rgb(108, 112, 134)))
        .title(Span::styled(title, Style::default().fg(GREEN).bold()))
}
fn button(
    f: &mut Frame,
    targets: &mut Targets,
    area: Rect,
    label: &str,
    action: Action,
    active: bool,
) {
    if area.is_empty() {
        return;
    }
    f.render_widget(
        Paragraph::new(label).style(if active {
            Style::default().fg(GREEN).bg(STATUS).bold()
        } else {
            Style::default().fg(Color::Gray)
        }),
        area,
    );
    targets.push((area, action));
}

fn meter(value: &str) -> String {
    match value.parse::<f64>().ok().filter(|v| v.is_finite()) {
        Some(percent) => {
            let fill = (percent.clamp(0., 100.) * 14. / 100.).round() as usize;
            format!(
                "{}{} {:3.0}%",
                "█".repeat(fill),
                "░".repeat(14 - fill),
                percent.clamp(0., 100.)
            )
        }
        None => "N/A".into(),
    }
}
fn library(f: &mut Frame, targets: &mut Targets, area: Rect, view: &View) {
    let inner = area;
    let [heading, body] =
        Layout::vertical([Constraint::Length(2), Constraint::Min(0)]).areas(inner);
    let columns = |rect| {
        Layout::horizontal([
            Constraint::Min(4),
            Constraint::Length(1),
            Constraint::Length(10),
            Constraint::Length(1),
            Constraint::Length(6),
            Constraint::Length(1),
            Constraint::Length(10),
        ])
        .split(rect)
    };
    let h = columns(Rect::new(
        heading.x,
        heading.y,
        heading.width,
        heading.height.min(1),
    ));
    for (col, label) in [
        (0, crate::i18n::t("file-name")),
        (2, crate::i18n::t("file-size")),
        (4, crate::i18n::t("file-time")),
        (6, crate::i18n::t("file-action")),
    ] {
        f.render_widget(Paragraph::new(label).fg(GREEN).bold(), h[col]);
    }
    for col in [1, 3, 5] {
        f.render_widget(Paragraph::new(" ").fg(CYAN), h[col]);
    }
    if heading.height > 1 {
        f.render_widget(
            Paragraph::new("─".repeat(heading.width as usize)).fg(CYAN),
            Rect::new(heading.x, heading.y + 1, heading.width, 1),
        );
    }
    if view.files.is_empty() {
        f.render_widget(
            Paragraph::new(crate::i18n::t("archive-empty")).fg(CYAN),
            body,
        );
    }
    let offset = if view.gallery_tab.is_some() {
        view.selected
            .saturating_sub(body.height.saturating_sub(1) as usize)
    } else {
        0
    };
    for (i, (path, size, time)) in view
        .files
        .iter()
        .enumerate()
        .skip(offset)
        .take(body.height as usize)
    {
        let row = Rect::new(body.x, body.y + (i - offset) as u16, body.width, 1);
        if view.gallery_tab.is_some() && i == view.selected {
            f.render_widget(Block::default().bg(STATUS), row);
        }
        let c = columns(row);
        for (index, text) in [(0, path), (2, size), (4, time)] {
            let label = if index == 0 {
                if path == "../" {
                    crate::i18n::t("archive-parent").into()
                } else {
                    let p = std::path::Path::new(path.trim_end_matches('/'));
                    format!(
                        "{}{}",
                        if path.ends_with('/') { "[DIR] " } else { "" },
                        p.file_name().unwrap_or_default().to_string_lossy()
                    )
                }
            } else {
                text.clone()
            };
            f.render_widget(Paragraph::new(label).fg(Color::Gray), c[index]);
        }
        for index in [1, 3, 5] {
            f.render_widget(Paragraph::new(" ").fg(CYAN), c[index]);
        }
        if view.gallery_tab.is_some() {
            targets.push((row, Action::Row(i)));
        }
        button(
            f,
            targets,
            c[6],
            crate::i18n::t("open"),
            Action::Open(path.clone()),
            false,
        );
    }
}

fn logo(
    f: &mut Frame,
    area: Rect,
    aspect: f32,
    targets: &mut Targets,
    view: Option<&View>,
    native_animation: bool,
) -> Rect {
    let custom = view
        .filter(|v| v.logo_mode != crate::logo_art::Mode::Standard)
        .and_then(|v| v.custom_logo_art.as_ref())
        .filter(|art| crate::logo_art::valid_width(art, view.map_or(32, |v| v.logo_art_width)));
    let mut width = area
        .width
        .saturating_sub(2)
        .min((f32::from(area.height.saturating_sub(5)) / aspect) as u16);
    let height = if let Some(art) = custom {
        let source_width = view.map_or(32, |v| v.logo_art_width);
        let rows = art.len() / source_width;
        let scale = (f32::from(area.width.saturating_sub(2)) / source_width as f32)
            .min(f32::from(area.height.saturating_sub(5)) / (rows as f32 * aspect))
            .min(1.);
        width = (source_width as f32 * scale).floor() as u16;
        (rows as f32 * scale * aspect).round().max(1.) as u16
    } else {
        (f32::from(width) * aspect).round() as u16
    };
    let x = area.x + (area.width - width) / 2;
    let y = area.y + area.height.saturating_sub(height + 4) / 2;
    if native_animation {
        // The native bitmap uses the unscaled GIF frame over the terminal background.
    } else if let Some(art) = custom {
        for row in 0..height {
            let spans = (0..width)
                .map(|col| {
                    let source_width = view.map_or(32, |v| v.logo_art_width);
                    let rows = art.len() / source_width;
                    let sx = ((usize::from(col) * 2 + 1) * source_width / (usize::from(width) * 2))
                        .min(source_width - 1);
                    let pixel = |half: usize| {
                        let sy = ((usize::from(row) * 4 + half * 2 + 1) * rows
                            / (usize::from(height) * 4))
                            .min(rows - 1);
                        art[sy * source_width + sx]
                            .background_color
                            .map(|[r, g, b]| Color::Rgb(r, g, b))
                    };
                    let (symbol, fg, bg) = match (pixel(0), pixel(1)) {
                        (Some(top), Some(bottom)) if top == bottom => ("█", top, bottom),
                        (Some(top), Some(bottom)) => ("▀", top, bottom),
                        (Some(top), None) => ("▀", top, Color::Reset),
                        (None, Some(bottom)) => ("▄", bottom, Color::Reset),
                        (None, None) => (" ", TEXT, Color::Reset),
                    };
                    Span::styled(symbol, Style::default().fg(fg).bg(bg))
                })
                .collect::<Vec<_>>();
            f.render_widget(
                Paragraph::new(Line::from(spans)),
                Rect::new(x, y + row, width, 1),
            );
        }
    } else {
        for row in 0..height {
            for col in 0..width {
                let color = |pixel_y: u16| {
                    let sx = ((usize::from(col) * 2 + 1) * 38 / (usize::from(width) * 2)).min(37);
                    let sy =
                        ((usize::from(pixel_y) * 2 + 1) * 38 / (usize::from(height) * 4)).min(37);
                    let c = LOGO[sy * 38 + sx];
                    c == 0
                };
                let (symbol, fg, bg) = match (color(row * 2), color(row * 2 + 1)) {
                    (true, true) => ('█', Color::White, Color::White),
                    (true, false) => ('▀', Color::White, Color::Reset),
                    (false, true) => ('▄', Color::White, Color::Reset),
                    (false, false) => (' ', TEXT, Color::Reset),
                };
                f.buffer_mut()[(x + col, y + row)]
                    .set_char(symbol)
                    .set_fg(fg)
                    .set_bg(bg);
            }
        }
    }
    let label = Rect::new(area.x, y.saturating_add(height + 1), area.width, 1).intersection(area);
    f.render_widget(
        Paragraph::new(concat!("Rewindly v", env!("CARGO_PKG_VERSION")))
            .fg(TEXT)
            .centered(),
        label,
    );
    let colors = [
        Color::Rgb(137, 180, 250),
        Color::Rgb(180, 190, 254),
        Color::Rgb(203, 166, 247),
        Color::Rgb(245, 194, 231),
        Color::Rgb(166, 227, 161),
        Color::Rgb(148, 226, 213),
    ];
    let palette_y = label.y.saturating_add(2);
    let palette_x = area.x + area.width.saturating_sub(12) / 2;
    for (index, color) in colors.into_iter().enumerate() {
        let rect = Rect::new(palette_x + index as u16 * 2, palette_y, 2, 1).intersection(area);
        f.render_widget(Paragraph::new("● ").fg(color), rect);
        if !rect.is_empty() {
            targets.push((rect, Action::Theme(index)));
        }
    }
    Rect::new(x, y, width, height)
}
fn hardware(f: &mut Frame, area: Rect, view: &View) {
    let panel = block(crate::i18n::t("hardware-title"));
    let inner = panel.inner(area);
    f.render_widget(panel, area);
    if view.hardware.is_empty() {
        f.render_widget(
            Paragraph::new(crate::i18n::t("collecting-metrics")).fg(TEXT),
            inner,
        );
        return;
    }
    let lines: Vec<Line> = view
        .hardware
        .iter()
        .map(|metric| {
            let mut spans = vec![Span::styled(
                format!(" {:<10} ", crate::i18n::label(&metric.name)),
                Style::default().fg(CYAN),
            )];
            if let Some(percent) = metric.percent {
                spans.push(Span::styled(
                    meter(&percent.to_string()),
                    Style::default().fg(GREEN),
                ));
            } else {
                spans.push(Span::styled(
                    metric.value.clone(),
                    Style::default().fg(TEXT),
                ));
            }
            Line::from(spans)
        })
        .collect();
    f.render_widget(Paragraph::new(lines), inner);
}
#[cfg(test)]
pub fn draw(f: &mut Frame, view: &View, hover: Option<Position>) -> Targets {
    draw_with_cell(f, view, hover, 0.5, false).0
}
pub fn draw_with_cell(
    f: &mut Frame,
    view: &View,
    hover: Option<Position>,
    aspect: f32,
    native_animation: bool,
) -> (Targets, Rect) {
    crate::i18n::set_language(&view.language);
    let mut targets = vec![];
    let area = f.area();
    f.render_widget(Block::default().bg(STATUS).fg(TEXT), area);
    let [body, footer] = Layout::vertical([Constraint::Min(0), Constraint::Length(1)])
        .horizontal_margin(1)
        .areas(area);
    let [left, right] =
        Layout::horizontal([Constraint::Percentage(38), Constraint::Percentage(62)]).areas(body);
    let custom_logo = logo(f, left, aspect, &mut targets, Some(view), native_animation);
    let hardware_height = if body.height >= 21 {
        10
    } else {
        (body.height / 3).max(1)
    };
    let [menu, gap, stats] = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(1),
        Constraint::Length(hardware_height),
    ])
    .areas(right);
    let _ = gap;
    let panel = block(if view.home.is_some() {
        " Rewindly "
    } else {
        view.page.as_str()
    });
    let inner = panel.inner(menu);
    f.render_widget(panel, menu);
    let [navigation, inner] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(inner);
    let [home_button, back_button] =
        Layout::horizontal([Constraint::Length(16), Constraint::Min(0)]).areas(navigation);
    button(
        f,
        &mut targets,
        home_button,
        crate::i18n::t("home-button"),
        Action::Home,
        false,
    );
    button(
        f,
        &mut targets,
        back_button,
        crate::i18n::t("back-button"),
        Action::Back,
        false,
    );
    if let Some(home) = &view.home {
        let [list, info, keys] = Layout::vertical([
            Constraint::Min(0),
            Constraint::Length(1),
            Constraint::Length(2),
        ])
        .areas(inner);
        let selected = hover
            .filter(|p| list.contains(*p))
            .map(|p| usize::from(p.y - list.y))
            .filter(|&i| i < 4)
            .unwrap_or(view.selected);
        let stride = 1;
        for (i, (label, action)) in [
            (
                if home.recording {
                    crate::i18n::t("menu-stop")
                } else {
                    crate::i18n::t("menu-record")
                },
                Action::Record,
            ),
            (crate::i18n::t("menu-replay"), Action::Replay),
            (crate::i18n::t("menu-settings"), Action::Settings),
            (crate::i18n::t("menu-gallery"), Action::Gallery),
        ]
        .into_iter()
        .enumerate()
        {
            let row = Rect::new(
                list.x + 1,
                list.y + i as u16 * stride,
                list.width.saturating_sub(2),
                1,
            )
            .intersection(list);
            button(
                f,
                &mut targets,
                row,
                &format!(
                    "{} [{}] {label}",
                    if selected == i { ">" } else { " " },
                    i + 1
                ),
                action,
                selected == i,
            );
        }
        f.render_widget(
            Paragraph::new(crate::i18n::f(
                "record-info",
                &[
                    ("arg0", home.video.clone()),
                    ("arg1", home.seconds.to_string()),
                    (
                        "arg2",
                        crate::i18n::t(if home.replay_enabled { "on" } else { "off" }).into(),
                    ),
                ],
            ))
            .fg(Color::Rgb(147, 153, 178)),
            info,
        );
        let [a, b] = Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).areas(keys);
        button(
            f,
            &mut targets,
            a,
            &crate::i18n::f("record-key-button", &[("arg0", view.hotkeys[0].clone())]),
            Action::RecordKey,
            false,
        );
        button(
            f,
            &mut targets,
            b,
            &crate::i18n::f("replay-key-button", &[("arg0", view.hotkeys[1].clone())]),
            Action::ReplayKey,
            false,
        );
    } else {
        let content = inner;
        if let Some(tab) = view.gallery_tab {
            let [bar, list] =
                Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(content);
            let [a, b] =
                Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
                    .areas(bar);
            button(
                f,
                &mut targets,
                a,
                crate::i18n::t("video-tab"),
                Action::Tab(0),
                tab == 0,
            );
            button(
                f,
                &mut targets,
                b,
                crate::i18n::t("replay-tab"),
                Action::Tab(1),
                tab == 1,
            );
            library(f, &mut targets, list, view);
        } else {
            let offset = view
                .selected
                .saturating_sub(content.height.saturating_sub(1) as usize);
            let selected = hover
                .filter(|p| content.contains(*p))
                .map(|p| usize::from(p.y - content.y) + offset)
                .filter(|&i| i < view.rows.len() && !view.editing && !view.binding)
                .unwrap_or(view.selected);
            for (i, row) in view
                .rows
                .iter()
                .enumerate()
                .skip(offset)
                .take(content.height as usize)
            {
                let rect = Rect::new(content.x, content.y + (i - offset) as u16, content.width, 1);
                button(
                    f,
                    &mut targets,
                    rect,
                    &format!("{} {row}", if i == selected { ">" } else { " " }),
                    Action::Row(i),
                    i == selected,
                );
            }
        }
    }
    hardware(f, stats, view);
    let [status, exit, settings] = Layout::horizontal([
        Constraint::Min(0),
        Constraint::Length(12),
        Constraint::Length(15),
    ])
    .areas(footer);
    f.render_widget(
        Paragraph::new(if view.message.is_empty() {
            view.status.as_str()
        } else {
            view.message.as_str()
        })
        .fg(Color::Rgb(147, 153, 178))
        .wrap(Wrap { trim: false }),
        status,
    );
    button(
        f,
        &mut targets,
        exit,
        crate::i18n::t("tray-button"),
        Action::Hide,
        false,
    );
    button(
        f,
        &mut targets,
        settings,
        crate::i18n::t("settings-button"),
        Action::Settings,
        false,
    );
    let (sin, cos) = view.angle.to_radians().sin_cos();
    let w = f32::from(area.width.saturating_sub(1));
    let h = f32::from(area.height.saturating_sub(1));
    let span = (w * aspect * sin.abs() + h * cos.abs()).max(1.);
    for y in area.y..area.bottom() {
        for x in area.x..area.right() {
            let t = 0.5
                + ((f32::from(x - area.x) - w / 2.) * aspect * sin
                    + (f32::from(y - area.y) - h / 2.) * cos)
                    / span;
            let c = crate::theme::background(view.colors, 0., 0., t, view.gradient);
            let cell = &mut f.buffer_mut()[(x, y)];
            if !native_animation
                && custom_logo.contains(Position::new(x, y))
                && cell.bg != Color::Reset
            {
                continue;
            }
            if matches!(cell.bg, STATUS | Color::Reset) {
                cell.set_bg(Color::Rgb(c[0], c[1], c[2]));
                if !custom_logo.contains(Position::new(x, y))
                    && !matches!(cell.symbol(), "●" | "█" | "░")
                {
                    cell.set_fg(Color::Rgb(
                        view.text_color[0],
                        view.text_color[1],
                        view.text_color[2],
                    ));
                }
            }
        }
    }
    if let Some(position) = hover
        && let Some((rect, action)) = targets.iter().rev().find(|(r, _)| r.contains(position))
        && (!view.editing && !view.binding
            || matches!(action, Action::Home | Action::Back)
            || matches!(action, Action::Row(i) if *i == view.selected))
    {
        for y in rect.y..rect.bottom() {
            for x in rect.x..rect.right() {
                f.buffer_mut()[(x, y)].set_style(Style::default().fg(STATUS).bg(CYAN));
            }
        }
    }
    (targets, custom_logo)
}

#[cfg(test)]
mod tests {
    #[test]
    fn microphone_rows_can_be_clicked_and_keyboard_selection_scrolls_into_view() {
        let mut v = view();
        v.home = None;
        v.page = "Выбор · Микрофон".into();
        v.rows = std::iter::once("Выключить".into())
            .chain((1..=20).map(|i| format!("Microphone {i}")))
            .collect();
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 28)).unwrap();
        for selected in [0, 1, 19, 20] {
            v.selected = selected;
            let mut targets = vec![];
            terminal.draw(|f| targets = draw(f, &v, None)).unwrap();
            let (r, _) = targets
                .iter()
                .find(|(_, a)| *a == Action::Row(selected))
                .unwrap();
            assert_eq!(hit(&targets, r.x, r.y), Some(Action::Row(selected)));
            assert_eq!(terminal.backend().buffer()[(r.x, r.y)].symbol(), ">");
            let text: String = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect();
            assert!(!text.contains("Введите значение"));
        }
    }
    use super::*;
    #[test]
    fn selection_arrow_matches_keyboard_and_hover_without_shifting_text() {
        let mut v = view();
        v.home = None;
        v.rows = vec!["1. Alpha".into(), "2. Beta".into(), "3. Gamma".into()];
        v.selected = 2;
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 28)).unwrap();
        let mut targets = vec![];
        terminal.draw(|f| targets = draw(f, &v, None)).unwrap();
        let row = |index| {
            targets
                .iter()
                .find(|(_, a)| *a == Action::Row(index))
                .unwrap()
                .0
        };
        for i in 0..3 {
            let r = row(i);
            assert_eq!(
                terminal.backend().buffer()[(r.x, r.y)].symbol(),
                if i == 2 { ">" } else { " " }
            );
            assert_eq!(
                terminal.backend().buffer()[(r.x + 2, r.y)].symbol(),
                (i + 1).to_string()
            );
        }
        let first = row(0);
        terminal
            .draw(|f| {
                draw(f, &v, Some(Position::new(first.x, first.y)));
            })
            .unwrap();
        for i in 0..3 {
            let r = row(i);
            assert_eq!(
                terminal.backend().buffer()[(r.x, r.y)].symbol(),
                if i == 0 { ">" } else { " " }
            );
        }
        v.editing = true;
        terminal
            .draw(|f| {
                draw(f, &v, Some(Position::new(first.x, first.y)));
            })
            .unwrap();
        assert_eq!(
            terminal.backend().buffer()[(first.x, first.y)].symbol(),
            " "
        );
        assert_ne!(terminal.backend().buffer()[(first.x, first.y)].bg, CYAN);
    }
    #[test]
    fn both_languages_render_in_narrow_windows_and_keep_actions() {
        let mut v = view();
        for language in ["en", "ru"] {
            v.language = language.into();
            for width in [32, 80, 100] {
                let mut terminal =
                    ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, 28)).unwrap();
                let mut targets = vec![];
                terminal.draw(|f| targets = draw(f, &v, None)).unwrap();
                assert!(targets.iter().any(|(_, a)| *a == Action::Record));
                if width == 100 {
                    let r = targets
                        .iter()
                        .find(|(_, a)| *a == Action::Settings)
                        .unwrap()
                        .0;
                    let text: String = (r.x..r.right())
                        .map(|x| terminal.backend().buffer()[(x, r.y)].symbol())
                        .collect();
                    assert!(text.contains(if language == "en" {
                        "Settings"
                    } else {
                        "Настройки"
                    }));
                }
            }
        }
    }
    #[test]
    fn navigation_buttons_exist_during_input_and_selection() {
        let mut v = view();
        v.home = None;
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 28)).unwrap();
        for editing in [false, true] {
            v.editing = editing;
            v.rows = vec!["value".into()];
            let mut targets = vec![];
            terminal.draw(|f| targets = draw(f, &v, None)).unwrap();
            for action in [Action::Home, Action::Back] {
                let (r, _) = targets.iter().find(|(_, a)| *a == action).unwrap();
                assert_eq!(hit(&targets, r.x, r.y), Some(action));
            }
            let text: String = terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .map(|c| c.symbol())
                .collect();
            assert!(text.contains("Hardware"));
            assert!(!text.contains("Hardware ·"));
            assert!(text.contains("Закрыть"));
        }
    }
    fn view() -> View {
        View {
            language: "ru".into(),
            logo_art_width: 32,
            logo_mode: crate::logo_art::Mode::Standard,
            custom_logo_art: None,
            colors: [[30, 30, 46], [205, 214, 244]],
            text_color: [205, 214, 244],
            angle: 0.,
            gradient: false,
            hardware: vec![
                crate::metrics::Metric {
                    name: "CPU".into(),
                    value: "12.0%".into(),
                    percent: Some(12.),
                },
                crate::metrics::Metric {
                    name: "GPU".into(),
                    value: "3.0%".into(),
                    percent: Some(3.),
                },
                crate::metrics::Metric {
                    name: "RAM".into(),
                    value: "120.0 MiB".into(),
                    percent: None,
                },
                crate::metrics::Metric {
                    name: "VRAM".into(),
                    value: "64.0 MiB".into(),
                    percent: None,
                },
                crate::metrics::Metric {
                    name: "Private".into(),
                    value: "90.0 MiB".into(),
                    percent: None,
                },
                crate::metrics::Metric {
                    name: "I/O".into(),
                    value: "R 0.00 / W 2.30 MiB/s".into(),
                    percent: None,
                },
                crate::metrics::Metric {
                    name: "Processes".into(),
                    value: "2 / 2 sampled".into(),
                    percent: None,
                },
            ],
            home: Some(crate::console::Home {
                video: "1080p / 144 FPS".into(),
                seconds: 30,
                recording: false,
                replay_enabled: true,
            }),
            files: vec![("Game/Replay.mp4".into(), "79.8 MB".into(), "18:30".into())],
            hotkeys: ["Alt+F9".into(), "Alt+F10".into()],
            page: "Главная".into(),
            gallery_tab: None,
            rows: vec![],
            selected: 0,
            message: String::new(),
            status: "[READY]".into(),
            accent: "Cyan".into(),
            show_logo: false,
            rounded_borders: true,
            editing: false,
            binding: false,
        }
    }
    #[test]
    fn logo_is_centered_binary_black_and_white() {
        assert!(LOGO.iter().all(|c| matches!(c, 0 | 255)));
        for y in 10usize..=27 {
            let depth = (y - 10).min(27 - y);
            for right in [16, 29] {
                assert_eq!(
                    (right - depth..=right)
                        .filter(|x| LOGO[y * 38 + x] == 0)
                        .count(),
                    depth + 1
                );
            }
        }
        let black: Vec<_> = (0..38)
            .flat_map(|y| {
                (0..38)
                    .filter(move |&x| LOGO[y * 38 + x] == 0)
                    .map(move |x| (x, y))
            })
            .collect();
        assert_eq!(
            black.iter().map(|p| p.0).min().unwrap() + black.iter().map(|p| p.0).max().unwrap(),
            37
        );
        assert_eq!(
            black.iter().map(|p| p.1).min().unwrap() + black.iter().map(|p| p.1).max().unwrap(),
            37
        );
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 28)).unwrap();
        terminal
            .draw(|f| {
                logo(f, f.area(), 0.5, &mut vec![], None, false);
            })
            .unwrap();
        for cell in terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .filter(|c| c.symbol() == "█")
        {
            assert_eq!(cell.fg, Color::White);
            assert_eq!(cell.bg, Color::White);
        }
        assert!(
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .any(|c| c.symbol() == "█")
        );
    }
    #[test]
    fn custom_gradient_reaches_all_edges_and_keeps_palette_colors() {
        let mut v = view();
        v.gradient = true;
        v.angle = 0.;
        v.colors = [[10, 20, 30], [210, 220, 230]];
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 28)).unwrap();
        let mut targets = vec![];
        terminal.draw(|f| targets = draw(f, &v, None)).unwrap();
        let b = terminal.backend().buffer();
        assert_eq!(b[(0, 0)].bg, Color::Rgb(10, 20, 30));
        assert_eq!(b[(0, 27)].bg, Color::Rgb(210, 220, 230));
        let (r, _) = targets
            .iter()
            .find(|(_, a)| *a == Action::Theme(0))
            .unwrap();
        assert_eq!(b[(r.x, r.y)].fg, CYAN);
        v.angle = 90.;
        terminal
            .draw(|f| {
                draw(f, &v, None);
            })
            .unwrap();
        let b = terminal.backend().buffer();
        assert_eq!(b[(0, 0)].bg, Color::Rgb(10, 20, 30));
        assert_eq!(b[(99, 0)].bg, Color::Rgb(210, 220, 230));
    }
    #[test]
    fn custom_logo_preserves_every_pixel_in_native_console_size() {
        let mut v = view();
        v.logo_mode = crate::logo_art::Mode::Color;
        v.logo_art_width = 32;
        v.custom_logo_art = Some(
            (0..32)
                .flat_map(|y| {
                    (0..32).map(move |x| crate::logo_art::StyledChar {
                        symbol: '█',
                        background_color: Some([x, y, 70]),
                    })
                })
                .collect(),
        );
        v.gradient = true;
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 28)).unwrap();
        terminal
            .draw(|f| {
                draw(f, &v, None);
            })
            .unwrap();
        let b = terminal.backend().buffer();
        let (x, y) = (0..28)
            .flat_map(|y| (0..100).map(move |x| (x, y)))
            .find(|&(x, y)| b[(x, y)].fg == Color::Rgb(0, 0, 70))
            .unwrap();
        for row in 0..16 {
            for col in 0..32 {
                let c = &b[(x + col, y + row)];
                assert_eq!(c.symbol(), "▀");
                assert_eq!(c.fg, Color::Rgb(col as u8, (row * 2) as u8, 70));
                assert_eq!(c.bg, Color::Rgb(col as u8, (row * 2 + 1) as u8, 70));
            }
        }
        for i in [0, 33, 2, 34] {
            v.custom_logo_art.as_mut().unwrap()[i] = crate::logo_art::StyledChar {
                symbol: ' ',
                background_color: None,
            };
        }
        terminal
            .draw(|f| {
                draw(f, &v, None);
            })
            .unwrap();
        let b = terminal.backend().buffer();
        assert_eq!(b[(x, y)].symbol(), "▄");
        assert_eq!(b[(x, y)].fg, Color::Rgb(0, 1, 70));
        assert_eq!(b[(x + 1, y)].symbol(), "▀");
        assert_eq!(b[(x + 1, y)].fg, Color::Rgb(1, 0, 70));
        assert_eq!(b[(x + 2, y)].symbol(), " ");
        assert_eq!(b[(x, y)].bg, b[(0, y)].bg);
        assert_eq!(b[(x + 1, y)].bg, b[(0, y)].bg);
        assert_eq!(b[(x + 2, y)].bg, b[(0, y)].bg);
    }
    #[test]
    fn native_gif_area_uses_the_same_theme_background_as_the_surroundings() {
        let mut v = view();
        v.logo_mode = crate::logo_art::Mode::Color;
        v.custom_logo_art = Some(vec![
            crate::logo_art::StyledChar {
                symbol: '█',
                background_color: Some([220, 120, 100])
            };
            1024
        ]);
        v.colors = [[36, 27, 46], [61, 43, 76]];
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 28)).unwrap();
        for gradient in [false, true] {
            v.gradient = gradient;
            let mut logo = Rect::default();
            terminal
                .draw(|f| logo = draw_with_cell(f, &v, None, 0.5, true).1)
                .unwrap();
            assert!(!logo.is_empty());
            let buffer = terminal.backend().buffer();
            for y in logo.y..logo.bottom() {
                for x in logo.x..logo.right() {
                    assert_eq!(buffer[(x, y)].bg, buffer[(0, y)].bg);
                    assert_eq!(buffer[(x, y)].symbol(), " ");
                }
            }
        }
    }

    #[test]
    fn custom_blocks_keep_background_colors_and_transparent_pixels_show_theme() {
        let mut v = view();
        v.hardware.clear();
        v.gradient = true;
        v.colors = [[10, 20, 30], [210, 220, 230]];
        v.logo_mode = crate::logo_art::Mode::Color;
        v.custom_logo_art = Some(vec![
            crate::logo_art::StyledChar {
                symbol: '█',
                background_color: Some([220, 120, 100])
            };
            1024
        ]);
        for (i, p) in v.custom_logo_art.as_mut().unwrap().iter_mut().enumerate() {
            if i % 32 < 16 {
                p.symbol = ' ';
                p.background_color = None;
            } else if i < 512 {
                p.background_color = Some([30, 30, 46]);
            }
        }
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(128, 36)).unwrap();
        terminal
            .draw(|f| {
                draw(f, &v, None);
            })
            .unwrap();
        let colored = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .filter(|c| c.symbol() == "█")
            .collect::<Vec<_>>();
        assert!(!colored.is_empty());
        assert!(
            colored
                .iter()
                .all(|c| [STATUS, Color::Rgb(220, 120, 100)].contains(&c.fg)
                    && [STATUS, Color::Rgb(220, 120, 100)].contains(&c.bg))
        );
        assert!(colored.iter().any(|c| c.bg == Color::Rgb(220, 120, 100)));
        assert!(colored.iter().any(|c| c.bg == STATUS));
        let b = terminal.backend().buffer();
        let x = (0..48)
            .find(|&x| (0..36).any(|y| b[(x, y)].symbol() == "█"))
            .unwrap();
        let y = (0..36).find(|&y| b[(x, y)].symbol() == "█").unwrap();
        assert_eq!(b[(x - 1, y)].symbol(), " ");
        assert_eq!(b[(x - 1, y)].bg, b[(0, y)].bg);
        v.logo_mode = crate::logo_art::Mode::Monochrome;
        for p in v.custom_logo_art.as_mut().unwrap() {
            if p.symbol == '█' {
                p.background_color = Some([80; 3]);
            }
        }
        terminal
            .draw(|f| {
                draw(f, &v, None);
            })
            .unwrap();
        assert!(
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .filter(|c| c.symbol() == "█")
                .all(|c| c.fg == Color::Rgb(80, 80, 80) && c.bg == c.fg)
        );
        v.custom_logo_art = Some(vec![]);
        terminal
            .draw(|f| {
                draw(f, &v, None);
            })
            .unwrap();
        assert!(
            terminal
                .backend()
                .buffer()
                .content()
                .iter()
                .any(|c| c.symbol() == "█")
        );
    }
    #[test]
    fn menu_has_four_actions_two_panels_and_embedded_logo() {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(100, 28)).unwrap();
        let mut v = view();
        if let Ok(path) = std::env::var("REWINDLY_LOGO_PREVIEW") {
            let mut cfg = crate::config::Config::default();
            crate::logo_art::load(&mut cfg, std::path::Path::new(&path)).unwrap();
            v.logo_art_width = cfg.logo_art_width;
            v.logo_mode = cfg.logo_mode;
            v.custom_logo_art = cfg.custom_logo_art;
        }
        let mut targets = vec![];
        terminal.draw(|f| targets = draw(f, &v, None)).unwrap();
        let buffer = terminal.backend().buffer();
        if let Ok(path) = std::env::var("REWINDLY_TUI_PREVIEW") {
            let cells: Vec<_> = (0..28)
                .map(|y| {
                    (0..100)
                        .map(|x| {
                            let cell = &buffer[(x, y)];
                            (
                                cell.symbol().to_owned(),
                                format!("{:?}", cell.fg),
                                format!("{:?}", cell.bg),
                            )
                        })
                        .collect::<Vec<_>>()
                })
                .collect();
            std::fs::write(path, serde_json::to_vec(&cells).unwrap()).unwrap();
        }
        let text = (0..28)
            .map(|y| {
                (0..100)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n");
        for expected in [
            "[1] Запись",
            "[2] Мгновенный повтор",
            "[3] Настройки",
            "[4] Галерея",
            "Hardware",
            "CPU",
            "GPU",
            "120.0 MiB",
            "█",
        ] {
            assert!(text.contains(expected), "Missing {expected}");
        }
        assert_eq!(text.matches('╭').count(), 2);
        assert!(!text.contains("System"));
        let positions: Vec<_> = [
            Action::Record,
            Action::Replay,
            Action::Settings,
            Action::Gallery,
        ]
        .iter()
        .map(|action| targets.iter().find(|(_, a)| a == action).unwrap().0.y)
        .collect();
        assert!(positions.windows(2).all(|p| p[0] < p[1]));
        println!("{text}");
    }
    #[test]
    fn buttons_resize_safely_and_hover_matches_reference_palette() {
        for (w, h) in [(128, 36), (80, 24), (40, 16), (15, 8)] {
            let mut terminal =
                ratatui::Terminal::new(ratatui::backend::TestBackend::new(w, h)).unwrap();
            let mut targets = vec![];
            terminal.draw(|f| targets = draw(f, &view(), None)).unwrap();
            for (r, action) in &targets {
                assert!(r.right() <= w && r.bottom() <= h);
                assert_eq!(hit(&targets, r.x, r.y), Some(action.clone()));
            }
            if w >= 80 {
                for action in [
                    Action::Record,
                    Action::Replay,
                    Action::Settings,
                    Action::Gallery,
                    Action::RecordKey,
                    Action::ReplayKey,
                ] {
                    assert!(
                        targets.iter().any(|(_, a)| *a == action),
                        "Missing {action:?}"
                    );
                }
            }
            if let Some((r, _)) = targets.iter().find(|(_, a)| *a == Action::Record) {
                let p = Position::new(r.x, r.y);
                terminal
                    .draw(|f| {
                        draw(f, &view(), Some(p));
                    })
                    .unwrap();
                let cell = &terminal.backend().buffer()[(p.x, p.y)];
                assert_eq!(cell.bg, CYAN);
                assert_eq!(cell.fg, STATUS);
            }
        }
    }
    #[test]
    fn settings_remain_clickable_while_hardware_is_visible() {
        let mut v = view();
        v.home = None;
        v.page = "Настройки".into();
        v.rows = (0..30).map(|i| format!("Setting {i}")).collect();
        v.selected = 25;
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        let mut targets = vec![];
        terminal.draw(|f| targets = draw(f, &v, None)).unwrap();
        let (r, action) = targets.iter().find(|(_, a)| *a == Action::Row(25)).unwrap();
        assert_eq!(hit(&targets, r.x, r.y), Some(action.clone()));
    }
    #[test]
    fn meters_and_click_boundaries_are_safe() {
        assert_eq!(meter("0"), "░░░░░░░░░░░░░░   0%");
        assert_eq!(meter("150"), "██████████████ 100%");
        assert_eq!(meter("N/A"), "N/A");
        assert_eq!(meter("NaN"), "N/A");
        let targets = vec![(Rect::new(3, 4, 10, 1), Action::Record)];
        assert_eq!(hit(&targets, 3, 4), Some(Action::Record));
        assert_eq!(hit(&targets, 13, 4), None);
        assert_eq!(hit(&targets, 3, 5), None);
    }
}
