use super::*;

pub struct GroupSearch {
    input: Entity<InputState>,
    store: Entity<Store>,
    shell: WeakEntity<Shell>,
    p: Palette,
    active: usize,
    _subscription: Subscription,
}

impl GroupSearch {
    pub fn new(store: Entity<Store>, shell: WeakEntity<Shell>, p: Palette, w: &mut Window, cx: &mut Context<Self>) -> Self {
        let zh = store.read(cx).zh();
        let input = field(
            "",
            tr(zh, "Search commands, groups or sessions…", "搜索命令、群聊或会话…"),
            w,
            cx,
        );
        input.update(cx, |s, cx| s.focus_handle(cx).focus(w, cx));
        let subscription = cx.subscribe_in(&input, w, |s: &mut Self, _, event: &InputEvent, w, cx| match event {
            InputEvent::Change => {
                s.active = 0;
                cx.notify();
            }
            InputEvent::PressEnter { .. } => {
                if let Some((key, _)) = s.entries(cx).get(s.active) {
                    s.run(key, w, cx);
                }
            }
            _ => {}
        });
        Self {
            input,
            store,
            shell,
            p,
            active: 0,
            _subscription: subscription,
        }
    }
    fn entries(&self, cx: &App) -> Vec<(String, String)> {
        let store = self.store.read(cx);
        let q = self.input.read(cx).value().to_lowercase();
        let mut entries = vec![("new".into(), tr(store.zh(), "New group chat…", "新建群聊…").into())];
        entries.extend(store.groups.iter().map(|g| (super::tab_key(&g.id), g.title.clone())));
        entries.extend(
            store
                .sessions
                .iter()
                .filter(|s| !s.archived)
                .map(|s| (s.id.clone(), s.title.clone())),
        );
        entries.retain(|(_, title)| title.to_lowercase().contains(&q));
        entries
    }
    fn run(&self, key: &str, w: &mut Window, cx: &mut Context<Self>) {
        let _ = self.shell.update(cx, |s, cx| {
            s.close_picker(cx);
            if key == "new" {
                s.start_group(None, None, w, cx);
            } else if let Some(id) = key.strip_prefix("group:") {
                s.open_group(id, w, cx);
            } else {
                s.open_session(key.into(), w, cx);
            }
        });
    }
}
impl Render for GroupSearch {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let items = self.entries(cx);
        let len = items.len();
        let p = self.p;
        panel(p)
            .id("command-palette")
            .on_key_down(cx.listener(move |s, e: &KeyDownEvent, _, cx| {
                match e.keystroke.key.as_str() {
                    "up" if len > 0 => s.active = (s.active + len - 1) % len,
                    "down" if len > 0 => s.active = (s.active + 1) % len,
                    "escape" => {
                        let _ = s.shell.update(cx, |s, cx| s.close_picker(cx));
                    }
                    _ => return,
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .child(Input::new(&self.input))
            .child(
                column()
                    .id("command-list")
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .children(items.into_iter().enumerate().map(|(i, (key, label))| {
                        button(format!("cmd-{key}"), label, p, true)
                            .when(self.active == i, |b| b.bg(p.fill_selected))
                            .on_click(cx.listener(move |s, _, w, cx| s.run(&key, w, cx)))
                    })),
            )
    }
}
