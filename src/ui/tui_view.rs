use super::{App, Dialog, PAGES, info, inline, name};
use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout, Margin, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Clear, List, ListItem, ListState, Paragraph, Tabs, Wrap},
};

const ACCENT: Color = Color::Rgb(101, 208, 186);
const MUTED: Color = Color::Rgb(152, 167, 176);
const RULE: Color = Color::Rgb(77, 92, 99);
const AMBER: Color = Color::Rgb(241, 186, 102);
fn strong() -> Style {
    Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)
}
fn frame_box(title: impl Into<String>, focused: bool) -> Block<'static> {
    Block::bordered()
        .title(format!(" {} ", title.into()))
        .border_style(Style::default().fg(if focused { ACCENT } else { RULE }))
}
fn popup(r: Rect) -> Rect {
    let height = r.height.saturating_sub(4).clamp(1, 34).min(r.height);
    let width = r
        .width
        .saturating_sub(if r.width > 60 { 8 } else { 2 })
        .clamp(1, 88)
        .min(r.width);
    Rect::new(
        r.x + (r.width - width) / 2,
        r.y + (r.height - height) / 2,
        width,
        height,
    )
}
fn chosen<'a>(
    items: impl IntoIterator<Item = ListItem<'a>>,
    at: usize,
    title: &str,
    f: &mut Frame,
    area: Rect,
) {
    let list = List::new(items)
        .block(frame_box(title, true))
        .highlight_style(strong().add_modifier(Modifier::REVERSED))
        .highlight_symbol("› ");
    let mut state = ListState::default().with_selected(Some(at));
    f.render_stateful_widget(list, area, &mut state);
}
// Keep list previews scannable. The detail action opens the full manifest and history.
fn preview(page: usize, row: &serde_json::Value) -> String {
    let columns = |v: &serde_json::Value, fields: &[&str]| {
        fields
            .iter()
            .filter_map(|key| v[*key].as_str())
            .filter(|text| !text.is_empty())
            .map(super::super::safe)
            .collect::<Vec<_>>()
            .join("  ·  ")
    };
    if page == 0 {
        let label = inline(&row["label"]);
        let fields: &[&str] = match label.as_str() {
            "Warnings" => &["message"],
            "Installed" => &["id", "version", "source_ref"],
            "Updates" => &["id", "status"],
            "Repositories" => &["alias", "auth", "status"],
            _ => &["action", "status"],
        };
        let mut lines: Vec<_> = row["items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|item| columns(item, fields))
            .collect();
        if lines.is_empty() {
            lines.push(
                match label.as_str() {
                    "Installed" => "No utilities installed.",
                    "Updates" => "No packages to check.",
                    "Repositories" => "No sources configured.",
                    _ => "No recent operations.",
                }
                .into(),
            );
        }
        return lines.join("\n");
    }
    if page == 5 {
        let mut lines = vec![
            columns(row, &["action", "status"]),
            inline(&row["operation_id"]),
        ];
        for (key, label) in [("started_at", "Started"), ("completed_at", "Completed")] {
            if let Some(at) = row[key].as_i64() {
                lines.push(format!("{label}  {at} (Unix time)"));
            }
        }
        if let (Some(start), Some(end)) = (row["started_at"].as_i64(), row["completed_at"].as_i64())
        {
            lines.push(format!("Duration  {}s", end.saturating_sub(start)));
        }
        if !row["error"].is_null() {
            lines.push(info(&row["error"]));
        }
        for item in row["result"]["items"].as_array().into_iter().flatten() {
            let mut outcome = columns(item, &["id", "alias", "status", "reason"]);
            if item["status"].is_null() && !item["error"].is_null() {
                outcome.push_str("  ·  failed");
            }
            lines.push(outcome);
            if !item["error"].is_null() {
                lines.push(info(&item["error"]));
            }
        }
        if row["result"]["items"].is_null() && !row["result"].is_null() {
            lines.push(info(&row["result"]));
        }
        return lines.join("\n");
    }
    if page == 1 || page == 2 {
        let mut lines = vec![name(row)];
        let desc = row["description"]
            .as_str()
            .or_else(|| row["manifest"]["package"]["description"].as_str());
        if let Some(text) = desc {
            lines.push(super::super::safe(text));
        }
        lines.push(String::new());
        for (key, label) in [
            ("version", "Version"),
            ("source_ref", "Following"),
            ("origin", "Source"),
            ("publisher", "Publisher"),
            ("category", "Category"),
            ("status", "Status"),
            ("publication", "Publication"),
        ] {
            if let Some(value) = row[key].as_str().filter(|s| !s.is_empty()) {
                lines.push(format!("{label}  {}", super::super::safe(value)));
            }
        }
        if let Some(releases) = row["known_releases"].as_array().filter(|v| !v.is_empty()) {
            let versions = releases
                .iter()
                .map(|r| inline(&r["version"]))
                .collect::<Vec<_>>()
                .join(", ");
            lines.push(format!("Known releases  {versions}"));
        }
        if !row["source"]["error"].is_null() {
            lines.push(info(&row["source"]["error"]));
        }
        if row["pinned"] == true {
            lines.push("Updates on hold".into());
        }
        if let Some(branches) = row["tracking"]["branches"]
            .as_array()
            .filter(|v| !v.is_empty())
        {
            lines.push(format!(
                "Branches  {}",
                branches.iter().map(inline).collect::<Vec<_>>().join(", ")
            ));
        }
        if let Some(c) = row["commit"].as_str() {
            lines.push(format!(
                "Commit  {}",
                c.chars().take(12).collect::<String>()
            ));
        }
        lines.push("\nd  Package details".into());
        return lines.join("\n");
    }
    info(row)
}
pub(super) fn draw(f: &mut Frame, a: &App) {
    let area = f.area();
    if area.height < 7 || area.width < 20 {
        f.render_widget(
            Paragraph::new("Kern · enlarge terminal\nq quit").style(strong()),
            area,
        );
        return;
    }
    let inner = area.inner(Margin {
        horizontal: 1,
        vertical: 0,
    });
    let chunks = Layout::vertical([
        Constraint::Length(2),
        Constraint::Length(2),
        Constraint::Min(1),
        Constraint::Length(2),
    ])
    .split(inner);
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(" Kern ", strong()),
            Span::styled(
                format!("  v{}", env!("CARGO_PKG_VERSION")),
                Style::default().fg(MUTED),
            ),
        ]))
        .block(Block::default()),
        chunks[0],
    );
    if inner.width >= 85 {
        let titles = PAGES
            .iter()
            .enumerate()
            .map(|(i, page)| Line::from(format!("{} {page}", i + 1)));
        f.render_widget(
            Tabs::new(titles)
                .select(a.page)
                .highlight_style(strong())
                .divider(" ")
                .padding("", ""),
            chunks[1],
        );
    } else {
        f.render_widget(
            Paragraph::new(format!(
                "‹  {}  ›    {}/{}",
                PAGES[a.page],
                a.page + 1,
                PAGES.len()
            ))
            .style(strong()),
            chunks[1],
        );
    }
    let content = chunks[2];
    let split = content.width >= 72;
    let areas = if split {
        Layout::default()
            .direction(Direction::Horizontal)
            .constraints([Constraint::Percentage(39), Constraint::Percentage(61)])
            .split(content)
            .to_vec()
    } else {
        vec![content, content]
    };
    if !a.focus || split {
        let mut page_title = if a.page == 1 && !a.search.is_empty() {
            format!("Store · {}", a.search)
        } else {
            PAGES[a.page].to_owned()
        };
        if !a.cursors.is_empty() {
            page_title.push_str(" · [ Previous");
        }
        if a.next_cursor.is_some() {
            page_title.push_str(" · ] Next");
        }
        if a.rows.is_empty() {
            let empty = if a.read_state == super::ReadState::Initial {
                "Reading local state…"
            } else {
                match a.page {
                    1 => "No packages match.",
                    2 => "No installed packages.",
                    3 => "No available updates.",
                    4 => "No repositories. Press a to add one.",
                    5 => "No recorded operations.",
                    _ => "No items.",
                }
            };
            f.render_widget(
                Paragraph::new(empty)
                    .style(Style::default().fg(MUTED))
                    .block(frame_box(page_title, !a.focus))
                    .wrap(Wrap { trim: false }),
                areas[0],
            );
        } else {
            let items = a.rows.iter().map(|v| {
                let title = name(v);
                let marked = if a.page == 3 && a.marked.contains(&title) {
                    "[x] "
                } else {
                    ""
                };
                let extra = v
                    .get("count")
                    .and_then(|n| n.as_u64())
                    .map(|s| format!("   {s}"))
                    .unwrap_or_default();
                let mut spans = vec![Span::raw(format!("{marked}{title}{extra}"))];
                if v["stale"] == true || v["update_available"] == true {
                    spans.push(Span::styled("  •", Style::default().fg(AMBER)))
                }
                ListItem::new(Line::from(spans))
            });
            let mut st = ListState::default().with_selected(Some(a.row));
            f.render_stateful_widget(
                List::new(items)
                    .block(frame_box(page_title, !a.focus))
                    .highlight_symbol("› ")
                    .highlight_style(strong()),
                areas[0],
                &mut st,
            );
        }
    }
    if a.focus || split {
        let value = a
            .rows
            .get(a.row)
            .map(|row| preview(a.page, row))
            .unwrap_or_default();
        f.render_widget(
            Paragraph::new(value)
                .wrap(Wrap { trim: false })
                .scroll((a.scroll, 0))
                .block(frame_box("Details", a.focus)),
            areas[1],
        );
    }
    let hint = if inner.width >= 80 {
        "← → Pages   j k Select   Tab Focus   Enter Actions   / Search   ? Help   q Quit"
    } else {
        "← → Pages   Enter Actions   ? Help   q Quit"
    };
    let status = if a.status.is_empty() {
        "".to_string()
    } else {
        format!("{}{}", if a.busy { "… " } else { "" }, a.status)
    };
    f.render_widget(
        Paragraph::new(vec![
            Line::styled(status, Style::default().fg(AMBER)),
            Line::styled(hint, Style::default().fg(MUTED)),
        ]),
        chunks[3],
    );
    if matches!(a.dialog, Dialog::None) {
        return;
    }
    let modal = popup(area);
    f.render_widget(Clear, modal);
    match &a.dialog {
        Dialog::Actions { items, at } => chosen(
            items.iter().map(|v| ListItem::new(v.label())),
            *at,
            "Actions · Enter to select · Esc to close",
            f,
            modal,
        ),
        Dialog::Choose {
            title,
            choices,
            at,
            method,
            options,
        } => {
            let frame = frame_box(title, true);
            let area = frame.inner(modal);
            f.render_widget(frame, modal);
            let rows = Layout::vertical([
                Constraint::Min(1),
                Constraint::Length(if method == "packages.update" { 4 } else { 3 }),
            ])
            .split(area);
            let list = List::new(choices.iter().map(|(s, _)| ListItem::new(s.as_str())))
                .highlight_style(strong().add_modifier(Modifier::REVERSED))
                .highlight_symbol("› ");
            f.render_stateful_widget(
                list,
                rows[0],
                &mut ListState::default().with_selected(Some(*at)),
            );
            let check = |on| if on { "[x]" } else { "[ ]" };
            let mut keys = vec![format!(
                "o   {} Use cached data (offline)",
                check(options.offline)
            )];
            if super::PlanOptions::supports_rewind(method, &choices[*at].1) {
                keys.push(format!(
                    "w   {} Request branch rewind approval",
                    check(options.rewind)
                ));
            }
            if method == "packages.update" {
                keys.push(format!(
                    "y   {} Request approval for fixed yanked releases",
                    check(options.yanked)
                ));
            }
            keys.push("Enter Review plan · Esc Cancel".into());
            f.render_widget(Paragraph::new(keys.join("\n")), rows[1]);
        }
        Dialog::Form { action, fields, at } => {
            let block = frame_box(action.label(), true);
            let body = block.inner(modal);
            f.render_widget(block, modal);
            let lines: Vec<_> = fields
                .iter()
                .enumerate()
                .flat_map(|(i, field)| {
                    [
                        Line::styled(
                            format!("{} {}", if i == *at { "›" } else { " " }, field.label),
                            if i == *at {
                                strong()
                            } else {
                                Style::default().fg(MUTED)
                            },
                        ),
                        Line::raw(format!(
                            "  {}{}",
                            field.value,
                            if i == *at { "▏" } else { "" }
                        )),
                    ]
                })
                .chain(std::iter::once(Line::styled(
                    "Tab next field · Enter continue · Esc cancel",
                    Style::default().fg(MUTED),
                )))
                .collect();
            let offset =
                ((*at * 2 + 2).saturating_sub(body.height as usize)).min(u16::MAX as usize) as u16;
            f.render_widget(
                Paragraph::new(lines)
                    .scroll((offset, 0))
                    .wrap(Wrap { trim: false }),
                body,
            );
        }
        Dialog::Details {
            title,
            value,
            offset,
        } => {
            f.render_widget(
                Paragraph::new(value.as_str())
                    .block(frame_box(format!("{title} · ↑ ↓ scroll · Esc"), true))
                    .scroll((*offset, 0))
                    .wrap(Wrap { trim: false }),
                modal,
            );
        }
        Dialog::Confirm {
            plan,
            needed,
            approved,
            offset,
        } => {
            let block = frame_box(format!("Review · {}", inline(&plan["action"])), true);
            let body = block.inner(modal);
            f.render_widget(block, modal);
            let areas = Layout::vertical([Constraint::Min(1), Constraint::Length(2)]).split(body);
            f.render_widget(
                Paragraph::new(info(&plan["params"]))
                    .wrap(Wrap { trim: false })
                    .scroll((*offset, 0)),
                areas[0],
            );
            let question = needed
                .get(approved.len())
                .map(|s| format!("Approve {}?", s.replace('_', " ")))
                .unwrap_or_else(|| "Apply this exact plan?".into());
            f.render_widget(
                Paragraph::new(vec![
                    Line::styled(question, Style::default().fg(AMBER)),
                    Line::raw("y Confirm · ↑ ↓ Scroll · Esc Cancel"),
                ]),
                areas[1],
            );
        }
        Dialog::None => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn refresh_activity_identifies_each_source_and_the_failure() {
        let row = json!({"action":"repositories.refresh","status":"partial","result":{"items":[
            {"alias":"available-source","status":"ready"},
            {"alias":"missing-source","error":{"code":"NETWORK_ERROR","message":"Refresh failed"}}
        ]}});
        let text = preview(5, &row);
        assert!(
            text.contains("available-source  ·  ready")
                && text.contains("missing-source  ·  failed"),
            "{text}"
        );
    }

    #[test]
    fn dashboard_and_activity_explain_who_failed_and_when() {
        let dashboard = preview(
            0,
            &json!({"label":"Warnings","items":[{"message":"source team: NETWORK_ERROR; refresh team"},{"message":"team/example requires jq"}]}),
        );
        assert!(
            dashboard.contains("refresh team") && dashboard.contains("requires jq"),
            "{dashboard}"
        );
        let activity = preview(
            5,
            &json!({"action":"packages.update","status":"partial","started_at":100,"completed_at":105,"result":{"items":[{"id":"team/one","status":"succeeded"},{"id":"team/two","status":"failed","error":"DEPENDENCY_MISSING: jq"}]}}),
        );
        assert!(
            activity.contains("5s")
                && activity.contains("team/two")
                && activity.contains("DEPENDENCY_MISSING: jq"),
            "{activity}"
        );
    }
}
