//! Modal for connecting to a remote Conductor: SSH folder discovery (default) or direct URL.

use crate::app_config::RemoteConductor;
use crate::icons::icon_colored;
use crate::remote_tunnel::RemoteWorkspaceEntry;
use crate::theme;
use crate::ui::add_worker::{render_field, render_input_box};
use crate::ui::widgets::status_dot;
use gpui::{div, prelude::*, px, rgba, AnyElement, FocusHandle, KeyDownEvent, MouseButton};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ConnectMode {
    #[default]
    SshTunnel,
    DirectUrl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RemoteField {
    #[default]
    Name,
    Url,
    Token,
    SshHost,
    SshKey,
    RemoteWorkspace,
}

/// Form state for the Connect Remote Conductor modal.
#[derive(Debug, Clone, Default)]
pub struct ConnectRemoteForm {
    pub mode: ConnectMode,
    pub field: RemoteField,
    pub selected_all: bool,
    pub name: String,
    pub url: String,
    pub token: String,
    pub ssh_host: String,
    pub ssh_key: String,
    pub remote_workspace: String,
    pub discovered: Vec<RemoteWorkspaceEntry>,
    pub selected_workspace: Option<String>,
    pub searching: bool,
    pub error: Option<String>,
    pub connecting: bool,
}

impl ConnectRemoteForm {
    pub fn open(&mut self) {
        self.field = self.default_field();
        self.selected_all = false;
        self.error = None;
        self.connecting = false;
        self.searching = false;
        self.discovered.clear();
        self.selected_workspace = None;
    }

    pub fn cancel(&mut self) {
        self.selected_all = false;
        self.error = None;
        self.connecting = false;
        self.searching = false;
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn set_mode(&mut self, mode: ConnectMode) {
        self.mode = mode;
        self.field = self.default_field();
        self.selected_all = false;
        self.error = None;
    }

    fn default_field(&self) -> RemoteField {
        match self.mode {
            ConnectMode::SshTunnel => RemoteField::SshHost,
            ConnectMode::DirectUrl => RemoteField::Name,
        }
    }

    pub fn active_mut(&mut self) -> Option<&mut String> {
        match self.field {
            RemoteField::Name if self.mode == ConnectMode::DirectUrl => Some(&mut self.name),
            RemoteField::Url if self.mode == ConnectMode::DirectUrl => Some(&mut self.url),
            RemoteField::Token if self.mode == ConnectMode::DirectUrl => Some(&mut self.token),
            RemoteField::SshHost if self.mode == ConnectMode::SshTunnel => Some(&mut self.ssh_host),
            RemoteField::SshKey if self.mode == ConnectMode::SshTunnel => Some(&mut self.ssh_key),
            RemoteField::RemoteWorkspace if self.mode == ConnectMode::SshTunnel => {
                Some(&mut self.remote_workspace)
            }
            _ => None,
        }
    }

    pub fn next_field(&mut self) {
        self.selected_all = false;
        self.field = match (self.mode, self.field) {
            (ConnectMode::DirectUrl, RemoteField::Name) => RemoteField::Url,
            (ConnectMode::DirectUrl, RemoteField::Url) => RemoteField::Token,
            (ConnectMode::DirectUrl, _) => RemoteField::Name,
            (ConnectMode::SshTunnel, RemoteField::SshHost) => RemoteField::SshKey,
            (ConnectMode::SshTunnel, RemoteField::SshKey) => RemoteField::RemoteWorkspace,
            (ConnectMode::SshTunnel, _) => RemoteField::SshHost,
        };
    }

    /// True when the SSH Open button can connect.
    pub fn can_open(&self) -> bool {
        if self.connecting {
            return false;
        }
        self.selected_workspace.is_some() || !self.remote_workspace.trim().is_empty()
    }

    pub fn target_workspace(&self) -> String {
        let typed = self.remote_workspace.trim();
        if !typed.is_empty() {
            return typed.to_owned();
        }
        self.selected_workspace
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .to_owned()
    }

    pub fn to_entry(&self) -> Result<RemoteConductor, String> {
        match self.mode {
            ConnectMode::DirectUrl => {
                let name = self.name.trim();
                if name.is_empty() {
                    return Err("Name is required.".to_owned());
                }
                let token = self.token.trim();
                if token.is_empty() {
                    return Err("Auth token is required.".to_owned());
                }
                let url = self.url.trim();
                if url.is_empty() {
                    return Err("URL is required.".to_owned());
                }
                if !url.starts_with("http://") && !url.starts_with("https://") {
                    return Err("URL must start with http:// or https://".to_owned());
                }
                Ok(RemoteConductor {
                    name: name.to_owned(),
                    url: url.to_owned(),
                    token: token.to_owned(),
                    ssh_host: None,
                    ssh_key: None,
                    remote_port: None,
                    remote_workspace: None,
                })
            }
            ConnectMode::SshTunnel => {
                let host = self.ssh_host.trim();
                if host.is_empty() {
                    return Err("SSH host is required.".to_owned());
                }
                let ws = self.target_workspace();
                if ws.is_empty() {
                    return Err("Remote folder is required.".to_owned());
                }
                let name = {
                    let n = self.name.trim();
                    if n.is_empty() {
                        workspace_basename(&ws)
                    } else {
                        n.to_owned()
                    }
                };
                let key = self.ssh_key.trim();
                Ok(RemoteConductor {
                    name,
                    url: String::new(),
                    token: String::new(),
                    ssh_host: Some(host.to_owned()),
                    ssh_key: if key.is_empty() {
                        None
                    } else {
                        Some(key.to_owned())
                    },
                    remote_port: None,
                    remote_workspace: Some(ws),
                })
            }
        }
    }
}

fn workspace_basename(path: &str) -> String {
    let trimmed = path.trim().trim_end_matches('/');
    trimmed
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty() && *s != "~")
        .unwrap_or("remote")
        .to_owned()
}

#[allow(clippy::too_many_arguments)]
pub fn render_connect_remote(
    form: &ConnectRemoteForm,
    focus: &FocusHandle,
    on_mode: impl Fn(ConnectMode, &mut gpui::App) + 'static,
    on_field: impl Fn(RemoteField, &mut gpui::App) + 'static,
    on_key: impl Fn(&KeyDownEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_pick_key: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_find: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_select_workspace: impl Fn(String, &mut gpui::App) + 'static,
    on_connect: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
    on_cancel: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let on_mode = std::rc::Rc::new(on_mode);
    let on_field = std::rc::Rc::new(on_field);
    let on_cancel = std::rc::Rc::new(on_cancel);
    let on_find = std::rc::Rc::new(on_find);
    let on_select_workspace = std::rc::Rc::new(on_select_workspace);

    let mut tabs = div()
        .p(px(2.0))
        .rounded(px(7.0))
        .bg(theme::bg_base())
        .border_1()
        .border_color(theme::border())
        .flex()
        .items_center()
        .gap(px(2.0));
    for (mode, label) in [
        (ConnectMode::SshTunnel, "SSH"),
        (ConnectMode::DirectUrl, "Direct URL"),
    ] {
        let active = form.mode == mode;
        let cb = on_mode.clone();
        tabs = tabs.child(
            div()
                .id(gpui::SharedString::from(format!("cr-tab-{label}")))
                .px(px(12.0))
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
                .on_click(move |_, _, app| cb(mode, app))
                .child(label),
        );
    }

    let name_field = render_field(
        "cr-f-name",
        "Name",
        "prod-gpu",
        &form.name,
        form.field == RemoteField::Name,
        form.selected_all && form.field == RemoteField::Name,
        {
            let cb = on_field.clone();
            move |_, _, app| cb(RemoteField::Name, app)
        },
    );

    let token_field = render_field(
        "cr-f-token",
        "Auth Token",
        "paste conductor auth token",
        &form.token,
        form.field == RemoteField::Token,
        form.selected_all && form.field == RemoteField::Token,
        {
            let cb = on_field.clone();
            move |_, _, app| cb(RemoteField::Token, app)
        },
    );

    let body = match form.mode {
        ConnectMode::DirectUrl => div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(name_field)
            .child(render_field(
                "cr-f-url",
                "URL",
                "http://host:9876",
                &form.url,
                form.field == RemoteField::Url,
                form.selected_all && form.field == RemoteField::Url,
                {
                    let cb = on_field.clone();
                    move |_, _, app| cb(RemoteField::Url, app)
                },
            ))
            .child(token_field),
        ConnectMode::SshTunnel => {
            let mut found_list = div().flex().flex_col().gap(px(4.0));
            for entry in &form.discovered {
                let selected = form.selected_workspace.as_deref() == Some(entry.dir.as_str());
                let dir = entry.dir.clone();
                let cb = on_select_workspace.clone();
                found_list = found_list.child(
                    div()
                        .id(gpui::SharedString::from(format!("cr-ws-{}", entry.dir)))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(6.0))
                        .bg(if selected {
                            theme::bg_elevated()
                        } else {
                            theme::bg_base()
                        })
                        .border_1()
                        .border_color(if selected {
                            theme::accent()
                        } else {
                            theme::border()
                        })
                        .hover(|s| s.bg(theme::bg_elevated()))
                        .cursor_pointer()
                        .on_click(move |_, _, app| cb(dir.clone(), app))
                        .child(status_dot(if entry.running {
                            theme::status_ok()
                        } else {
                            theme::status_idle()
                        }))
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_size(px(12.0))
                                        .text_color(theme::text_primary())
                                        .child(entry.name.clone()),
                                )
                                .child(
                                    div()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_size(px(10.0))
                                        .text_color(theme::text_muted())
                                        .child(entry.dir.clone()),
                                ),
                        )
                        .when(entry.running, |s| {
                            s.child(
                                div()
                                    .text_size(px(10.0))
                                    .text_color(theme::status_ok())
                                    .child("Running"),
                            )
                        }),
                );
            }
            let find_label = if form.searching {
                "Searching…"
            } else {
                "Find Workspaces"
            };
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(render_field(
                    "cr-f-ssh-host",
                    "SSH Host",
                    "ubuntu@130.61.42.68",
                    &form.ssh_host,
                    form.field == RemoteField::SshHost,
                    form.selected_all && form.field == RemoteField::SshHost,
                    {
                        let cb = on_field.clone();
                        move |_, _, app| cb(RemoteField::SshHost, app)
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
                                        "cr-f-ssh-key",
                                        "~/.ssh/id_ed25519",
                                        &form.ssh_key,
                                        form.field == RemoteField::SshKey,
                                        form.selected_all && form.field == RemoteField::SshKey,
                                        {
                                            let cb = on_field.clone();
                                            move |_, _, app| cb(RemoteField::SshKey, app)
                                        },
                                    )
                                    .flex_1(),
                                )
                                .child(
                                    div()
                                        .id("cr-pick-key")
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
                .child(render_field(
                    "cr-f-remote-workspace",
                    "Remote Folder (optional)",
                    "~/.storycast/workspaces",
                    &form.remote_workspace,
                    form.field == RemoteField::RemoteWorkspace,
                    form.selected_all && form.field == RemoteField::RemoteWorkspace,
                    {
                        let cb = on_field.clone();
                        move |_, _, app| cb(RemoteField::RemoteWorkspace, app)
                    },
                ))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .id("cr-find-workspaces")
                                .px(px(12.0))
                                .py(px(7.0))
                                .rounded(px(7.0))
                                .bg(theme::bg_base())
                                .border_1()
                                .border_color(theme::border_strong())
                                .hover(|s| s.bg(theme::bg_elevated()))
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .text_size(px(12.0))
                                .font_weight(gpui::FontWeight::MEDIUM)
                                .text_color(if form.searching {
                                    theme::text_muted()
                                } else {
                                    theme::text_primary()
                                })
                                .cursor_pointer()
                                .on_click({
                                    let cb = on_find.clone();
                                    move |ev, window, app| cb(ev, window, app)
                                })
                                .child(icon_colored("search", 12.0, theme::text_secondary()))
                                .child(find_label),
                        )
                        .when(form.selected_workspace.is_some(), |s| {
                            s.child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(theme::status_ok())
                                    .child("Workspace selected"),
                            )
                        }),
                )
                .when(!form.discovered.is_empty(), |s| s.child(found_list))
        }
    };

    let mut content = div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(body);

    if let Some(err) = &form.error {
        content = content.child(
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
                        .child(err.clone()),
                ),
        );
    }

    let primary_enabled = match form.mode {
        ConnectMode::SshTunnel => form.can_open(),
        ConnectMode::DirectUrl => !form.connecting,
    };
    let connect_label = if form.connecting {
        "Connecting…"
    } else {
        match form.mode {
            ConnectMode::SshTunnel => "Open",
            ConnectMode::DirectUrl => "Connect",
        }
    };
    content = content.child(
        div()
            .pt(px(4.0))
            .flex()
            .items_center()
            .justify_end()
            .gap(px(8.0))
            .child(
                div()
                    .id("cr-cancel")
                    .px(px(12.0))
                    .py(px(7.0))
                    .rounded(px(7.0))
                    .bg(theme::bg_base())
                    .border_1()
                    .border_color(theme::border_strong())
                    .hover(|s| s.bg(theme::bg_elevated()))
                    .text_size(px(12.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(theme::text_primary())
                    .cursor_pointer()
                    .on_click({
                        let cb = on_cancel.clone();
                        move |ev, window, app| cb(ev, window, app)
                    })
                    .child("Cancel"),
            )
            .child(
                div()
                    .id("cr-connect")
                    .px(px(14.0))
                    .py(px(7.0))
                    .rounded(px(7.0))
                    .bg(if primary_enabled {
                        theme::accent()
                    } else {
                        theme::bg_elevated()
                    })
                    .text_size(px(12.0))
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .text_color(if primary_enabled {
                        theme::bg_base()
                    } else {
                        theme::text_muted()
                    })
                    .cursor_pointer()
                    .on_click(on_connect)
                    .child(connect_label),
            ),
    );

    div()
        .id("cr-backdrop")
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
                .w(px(420.0))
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
                                .id("cr-close")
                                .w(px(26.0))
                                .h(px(26.0))
                                .rounded(px(5.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .hover(|s| s.bg(theme::bg_hover()))
                                .cursor_pointer()
                                .on_click({
                                    let cb = on_cancel.clone();
                                    move |ev, window, app| cb(ev, window, app)
                                })
                                .child(icon_colored("x", 14.0, theme::text_muted())),
                        ),
                )
                .child(content),
        )
        .into_any_element()
}
