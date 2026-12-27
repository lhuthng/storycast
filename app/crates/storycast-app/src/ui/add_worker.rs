//! In-app obsidian-styled Add Worker modal (Conductor host, This device, SSH).

use crate::icons::icon_colored;
use crate::theme;
use crate::ui::widgets::status_dot;
use gpui::{div, prelude::*, px, rgba, AnyElement, FocusHandle, KeyDownEvent, MouseButton};

/// Active target inside the Add Worker modal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AddWorkerTab {
    ConductorHost,
    #[default]
    ThisDevice,
    Ssh,
}

/// Active text field inside the SSH tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SshField {
    #[default]
    Host,
    Alias,
    KeyPath,
}

/// Result of probing SSH host readiness from the modal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostTestState {
    Testing,
    Ok(bm_protocol::HostProbe),
    Err(String),
}

/// Form state for the in-app Add Worker modal.
#[derive(Debug, Clone, Default)]
pub struct AddWorkerForm {
    pub open: bool,
    pub tab: AddWorkerTab,
    pub field: SshField,
    pub selected_all: bool,
    pub host: String,
    pub alias: String,
    pub key_path: String,
    pub test_state: Option<HostTestState>,
}

impl AddWorkerForm {
    pub fn open_default(&mut self, is_remote: bool, has_local: bool) {
        self.open = true;
        self.tab = if has_local {
            AddWorkerTab::Ssh
        } else if is_remote {
            AddWorkerTab::ConductorHost
        } else {
            AddWorkerTab::ThisDevice
        };
        self.field = SshField::Host;
        self.selected_all = false;
        self.test_state = None;
    }

    pub fn active_buf_mut(&mut self) -> &mut String {
        match self.field {
            SshField::Host => &mut self.host,
            SshField::Alias => &mut self.alias,
            SshField::KeyPath => &mut self.key_path,
        }
    }

    pub fn active_buf(&self) -> &str {
        match self.field {
            SshField::Host => &self.host,
            SshField::Alias => &self.alias,
            SshField::KeyPath => &self.key_path,
        }
    }

    pub fn next_field(&mut self) {
        self.selected_all = false;
        self.field = match self.field {
            SshField::Host => SshField::Alias,
            SshField::Alias => SshField::KeyPath,
            SshField::KeyPath => SshField::Host,
        };
    }

    pub fn clear(&mut self) {
        self.host.clear();
        self.alias.clear();
        self.key_path.clear();
        self.selected_all = false;
        self.test_state = None;
        self.open = false;
    }
}

#[allow(clippy::too_many_arguments)]
pub fn render_add_worker_modal(
    form: &AddWorkerForm,
    focus: &FocusHandle,
    is_remote: bool,
    fleet_addr: &str,
    on_tab: impl Fn(AddWorkerTab, &mut gpui::App) + 'static,
    on_field: impl Fn(SshField, &mut gpui::App) + 'static,
    on_key: impl Fn(&KeyDownEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_pick_key: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_test_host: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_submit_ssh: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_start_local: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_start_device: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_copy_token: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_close: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let on_tab = std::rc::Rc::new(on_tab);
    let on_field = std::rc::Rc::new(on_field);
    let active_tab = if is_remote || form.tab != AddWorkerTab::ConductorHost {
        form.tab
    } else {
        AddWorkerTab::ThisDevice
    };

    let mut tabs_vec = Vec::new();
    if is_remote {
        tabs_vec.push((AddWorkerTab::ConductorHost, "Conductor host"));
    }
    tabs_vec.push((AddWorkerTab::ThisDevice, "This device"));
    tabs_vec.push((AddWorkerTab::Ssh, "Another machine (SSH)"));

    let mut tabs = div()
        .p(px(2.0))
        .rounded(px(7.0))
        .bg(theme::bg_base())
        .border_1()
        .border_color(theme::border())
        .flex()
        .items_center()
        .gap(px(2.0));
    for (t, label) in tabs_vec {
        let active = active_tab == t;
        let cb = on_tab.clone();
        tabs = tabs.child(
            div()
                .id(gpui::SharedString::from(format!("aw-tab-{label}")))
                .px(px(9.0))
                .py(px(4.0))
                .rounded(px(5.0))
                .bg(if active {
                    theme::bg_elevated()
                } else {
                    theme::bg_base()
                })
                .text_size(px(12.0))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(if active {
                    theme::text_primary()
                } else {
                    theme::text_muted()
                })
                .hover(|s| s.text_color(theme::text_primary()))
                .cursor_pointer()
                .on_click(move |_, _, app| cb(t, app))
                .child(label),
        );
    }

    let subtitle = match active_tab {
        AddWorkerTab::ConductorHost => {
            "Runs bm worker on the Conductor machine, right beside the Conductor."
        }
        AddWorkerTab::ThisDevice if is_remote => {
            "Runs bm worker on this computer and dials out to the remote Conductor."
        }
        AddWorkerTab::ThisDevice => {
            "Runs bm worker on this computer, next to the local Conductor."
        }
        AddWorkerTab::Ssh => "Installs and runs bm worker on another machine over SSH.",
    };

    let body: AnyElement = match active_tab {
        AddWorkerTab::Ssh => {
            let can_submit = !form.host.trim().is_empty();
            let mut footer = div()
                .pt(px(4.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0));

            let test_badge: AnyElement = match &form.test_state {
                Some(HostTestState::Testing) => div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(status_dot(theme::status_warn()))
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme::status_warn())
                            .child("Testing…"),
                    )
                    .into_any_element(),
                Some(HostTestState::Ok(probe)) => {
                    let ready = probe.missing_conductor.is_empty()
                        && probe.missing_worker.is_empty()
                        && probe.warnings.is_empty();
                    let color = if ready {
                        theme::status_ok()
                    } else {
                        theme::status_warn()
                    };
                    let label = if ready { "Ready" } else { "Checked" };
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(status_dot(color))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(color)
                                .child(format!("{label} ({})", probe.target)),
                        )
                        .into_any_element()
                }
                Some(HostTestState::Err(err)) => div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .overflow_hidden()
                    .child(status_dot(theme::status_err()))
                    .child(
                        div()
                            .max_w(px(170.0))
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(11.0))
                            .text_color(theme::status_err())
                            .child(err.clone()),
                    )
                    .into_any_element(),
                None => div().into_any_element(),
            };

            footer = footer.child(test_badge).child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id("aw-ssh-test")
                            .px(px(12.0))
                            .py(px(7.0))
                            .rounded(px(7.0))
                            .bg(theme::bg_base())
                            .border_1()
                            .border_color(theme::border_strong())
                            .hover(|s| s.bg(theme::bg_elevated()))
                            .text_size(px(12.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(if can_submit {
                                theme::text_primary()
                            } else {
                                theme::text_muted()
                            })
                            .cursor_pointer()
                            .on_click(on_test_host)
                            .child("Check"),
                    )
                    .child(
                        div()
                            .id("aw-ssh-submit")
                            .px(px(14.0))
                            .py(px(7.0))
                            .rounded(px(7.0))
                            .bg(if can_submit {
                                theme::accent()
                            } else {
                                theme::bg_elevated()
                            })
                            .text_size(px(12.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(if can_submit {
                                theme::bg_base()
                            } else {
                                theme::text_muted()
                            })
                            .cursor_pointer()
                            .on_click(on_submit_ssh)
                            .child("Connect"),
                    ),
            );
            let probe_strip: Option<AnyElement> = match &form.test_state {
                Some(HostTestState::Ok(probe)) => Some(render_probe_strip(probe)),
                Some(HostTestState::Err(err)) => Some(render_probe_error(err)),
                _ => None,
            };

            let mut ssh_body = div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(render_field(
                    "aw-f-host",
                    "Host",
                    "user@192.168.1.50",
                    &form.host,
                    form.field == SshField::Host,
                    form.selected_all && form.field == SshField::Host,
                    {
                        let cb = on_field.clone();
                        move |_, _, app| cb(SshField::Host, app)
                    },
                ))
                .child(render_field(
                    "aw-f-alias",
                    "Alias (optional)",
                    "thang",
                    &form.alias,
                    form.field == SshField::Alias,
                    form.selected_all && form.field == SshField::Alias,
                    {
                        let cb = on_field.clone();
                        move |_, _, app| cb(SshField::Alias, app)
                    },
                ))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(theme::text_secondary())
                                .child("SSH Key (optional)"),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    render_input_box(
                                        "aw-f-key",
                                        "~/.ssh/id_ed25519",
                                        &form.key_path,
                                        form.field == SshField::KeyPath,
                                        form.selected_all && form.field == SshField::KeyPath,
                                        move |_, _, app| on_field(SshField::KeyPath, app),
                                    )
                                    .flex_1(),
                                )
                                .child(
                                    div()
                                        .id("aw-pick-key")
                                        .w(px(34.0))
                                        .h(px(34.0))
                                        .rounded(px(7.0))
                                        .bg(theme::bg_base())
                                        .border_1()
                                        .border_color(theme::border_strong())
                                        .hover(|s| s.bg(theme::bg_elevated()))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .on_click(on_pick_key)
                                        .child(icon_colored(
                                            "folder-open",
                                            14.0,
                                            theme::text_secondary(),
                                        )),
                                ),
                        ),
                )
                .child(footer);
            if let Some(strip) = probe_strip {
                ssh_body = ssh_body.child(strip);
            }
            ssh_body.into_any_element()
        }
        AddWorkerTab::ThisDevice => div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(7.0))
                    .bg(theme::bg_base())
                    .border_1()
                    .border_color(theme::border())
                    .text_size(px(12.0))
                    .text_color(theme::text_secondary())
                    .child(fleet_addr.to_owned()),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id("aw-copy-token")
                            .px(px(12.0))
                            .py(px(7.0))
                            .rounded(px(7.0))
                            .bg(theme::bg_elevated())
                            .border_1()
                            .border_color(theme::border_strong())
                            .hover(|s| s.border_color(theme::text_muted()))
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .text_size(px(12.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme::text_primary())
                            .cursor_pointer()
                            .on_click(on_copy_token)
                            .child(icon_colored("external-link", 13.0, theme::text_primary()))
                            .child("Copy Join Command"),
                    )
                    .child(
                        div()
                            .id("aw-start-device")
                            .px(px(14.0))
                            .py(px(7.0))
                            .rounded(px(7.0))
                            .bg(theme::accent())
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .text_size(px(12.0))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(theme::bg_base())
                            .cursor_pointer()
                            .on_click(on_start_device)
                            .child(icon_colored("cpu", 14.0, theme::bg_base()))
                            .child("Start Worker Here"),
                    ),
            )
            .into_any_element(),
        AddWorkerTab::ConductorHost => div()
            .flex()
            .justify_end()
            .pt(px(4.0))
            .child(
                div()
                    .id("aw-start-local")
                    .px(px(14.0))
                    .py(px(7.0))
                    .rounded(px(7.0))
                    .bg(theme::accent())
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .text_size(px(12.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme::bg_base())
                    .cursor_pointer()
                    .on_click(on_start_local)
                    .child(icon_colored("instrument", 14.0, theme::bg_base()))
                    .child("Start Worker on Conductor Host"),
            )
            .into_any_element(),
    };

    div()
        .id("aw-backdrop")
        .absolute()
        .top(px(0.0))
        .left(px(0.0))
        .right(px(0.0))
        .bottom(px(0.0))
        .bg(rgba(0x00000088))
        .flex()
        .items_center()
        .justify_center()
        .track_focus(focus)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_move(|_, _, cx| cx.stop_propagation())
        .on_key_down(on_key)
        .child(
            div()
                .w(px(460.0))
                .p(px(16.0))
                .bg(theme::bg_surface())
                .border_1()
                .border_color(theme::border_strong())
                .rounded(px(12.0))
                .flex()
                .flex_col()
                .gap(px(14.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(tabs)
                        .child(
                            div()
                                .id("aw-close")
                                .w(px(26.0))
                                .h(px(26.0))
                                .rounded(px(5.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .hover(|s| s.bg(theme::bg_hover()))
                                .cursor_pointer()
                                .on_click(on_close)
                                .child(icon_colored("x", 14.0, theme::text_muted())),
                        ),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_secondary())
                        .child(subtitle),
                )
                .child(body),
        )
        .into_any_element()
}

fn render_probe_strip(probe: &bm_protocol::HostProbe) -> AnyElement {
    let mut missing: Vec<&str> = Vec::new();
    for name in probe
        .missing_conductor
        .iter()
        .chain(probe.missing_worker.iter())
    {
        if !missing.contains(&name.as_str()) {
            missing.push(name.as_str());
        }
    }
    let ready = missing.is_empty() && probe.warnings.is_empty();
    let mut strip = div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(7.0))
        .bg(theme::bg_base())
        .border_1()
        .border_color(theme::border())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(status_dot(if ready {
                    theme::status_ok()
                } else {
                    theme::status_warn()
                }))
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme::text_primary())
                        .child(format!(
                            "{} · {} free",
                            probe.target,
                            gib(probe.disk_free_bytes)
                        )),
                ),
        );
    if !missing.is_empty() {
        strip = strip.child(
            div()
                .text_size(px(11.0))
                .text_color(theme::status_warn())
                .child(format!("Missing: {}", missing.join(", "))),
        );
    }
    for warning in &probe.warnings {
        strip = strip.child(
            div()
                .text_size(px(11.0))
                .text_color(theme::status_warn())
                .child(warning.clone()),
        );
    }
    strip.into_any_element()
}

fn render_probe_error(err: &str) -> AnyElement {
    div()
        .flex()
        .items_start()
        .gap(px(6.0))
        .px(px(10.0))
        .py(px(8.0))
        .rounded(px(7.0))
        .bg(theme::bg_base())
        .border_1()
        .border_color(theme::border())
        .child(status_dot(theme::status_err()))
        .child(
            div()
                .text_size(px(11.0))
                .text_color(theme::status_err())
                .child(err.to_owned()),
        )
        .into_any_element()
}

fn gib(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
}

pub(crate) fn render_field(
    id: &'static str,
    label: &'static str,
    placeholder: &'static str,
    value: &str,
    focused: bool,
    selected_all: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(5.0))
        .child(
            div()
                .text_size(px(11.0))
                .text_color(theme::text_secondary())
                .child(label),
        )
        .child(render_input_box(
            id,
            placeholder,
            value,
            focused,
            selected_all,
            on_click,
        ))
}

pub(crate) fn render_input_box(
    id: &'static str,
    placeholder: &'static str,
    value: &str,
    focused: bool,
    selected_all: bool,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<gpui::Div> {
    let display = if value.is_empty() {
        if focused {
            "|".to_owned()
        } else {
            placeholder.to_owned()
        }
    } else if focused && !selected_all {
        format!("{value}|")
    } else {
        value.to_owned()
    };
    let color = if value.is_empty() && !focused {
        theme::text_muted()
    } else {
        theme::text_primary()
    };

    div()
        .id(id)
        .h(px(34.0))
        .px(px(10.0))
        .rounded(px(7.0))
        .bg(theme::bg_base())
        .border_1()
        .border_color(if focused {
            theme::accent()
        } else {
            theme::border_strong()
        })
        .flex()
        .items_center()
        .overflow_hidden()
        .text_size(px(12.0))
        .text_color(color)
        .cursor_text()
        .on_click(on_click)
        .child(
            div()
                .px(px(2.0))
                .rounded(px(3.0))
                .bg(if selected_all && !value.is_empty() {
                    rgba(0x6b9cff44)
                } else {
                    rgba(0x00000000)
                })
                .child(display),
        )
}
