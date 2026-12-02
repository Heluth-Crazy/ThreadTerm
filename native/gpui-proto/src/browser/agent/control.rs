use super::*;

use executor::{ActionOperation, ActionReply, ActionRequest};

pub(super) fn is_action(tool: &str) -> bool {
    matches!(
        tool,
        "browser_navigate"
            | "browser_click"
            | "browser_type"
            | "browser_hover"
            | "browser_press_key"
            | "browser_select_option"
    )
}

fn action_request(
    tool: &str,
    arguments: &Value,
    origin: &str,
) -> Result<ActionOperation, &'static str> {
    if tool == "browser_navigate" {
        let url = arguments["url"]
            .as_str()
            .ok_or("browser_navigation_rejected")?;
        let parsed = url::Url::parse(url).map_err(|_| "browser_navigation_rejected")?;
        if !matches!(parsed.scheme(), "http" | "https")
            || !parsed.username().is_empty()
            || parsed.password().is_some()
            || parsed.origin().ascii_serialization() != origin
        {
            return Err("browser_navigation_rejected");
        }
        return Ok(ActionOperation::Navigate { url: parsed.into() });
    }
    let reference = arguments["ref"]
        .as_str()
        .ok_or("browser_stale_ref")?
        .to_owned();
    match tool {
        "browser_click" => Ok(ActionOperation::Click { reference }),
        "browser_hover" => Ok(ActionOperation::Hover { reference }),
        "browser_type" => {
            let text = string_argument(arguments, "text")?;
            Ok(ActionOperation::Type { reference, text })
        }
        "browser_press_key" => {
            let key = string_argument(arguments, "key")?;
            if !PAGE_KEYS.contains(&key.as_str()) {
                return Err("browser_action_failed");
            }
            Ok(ActionOperation::PressKey { reference, key })
        }
        "browser_select_option" => {
            let values = arguments["values"]
                .as_array()
                .ok_or("browser_action_failed")?;
            let values: Vec<_> = values
                .iter()
                .map(Value::as_str)
                .collect::<Option<_>>()
                .ok_or("browser_action_failed")?;
            if values.len() > 100
                || values.iter().map(|v| v.len()).sum::<usize>() > 16 * 1024
                || values.iter().any(|v| v.contains('\0'))
            {
                return Err("browser_action_failed");
            }
            Ok(ActionOperation::SelectOption {
                reference,
                values: values.into_iter().map(str::to_owned).collect(),
            })
        }
        _ => Err("browser_action_failed"),
    }
}

const PAGE_KEYS: [&str; 14] = [
    "Enter",
    "Tab",
    "Escape",
    "Backspace",
    "Delete",
    "ArrowUp",
    "ArrowDown",
    "ArrowLeft",
    "ArrowRight",
    "Home",
    "End",
    "PageUp",
    "PageDown",
    "Space",
];

fn string_argument(arguments: &Value, key: &str) -> Result<String, &'static str> {
    arguments[key]
        .as_str()
        .filter(|v| v.len() <= 16 * 1024 && !v.contains('\0'))
        .map(str::to_owned)
        .ok_or("browser_action_failed")
}

fn rejected(code: &str) -> Value {
    json!({"outcome":"failed","code":code})
}

fn completed(source: Value, navigation: Option<bool>) -> Value {
    let mut result = json!({"outcome":"completed","source":source});
    if let Some(sharing_revoked) = navigation {
        result["navigation"] = json!({"admitted":true, "sharingRevoked":sharing_revoked});
    }
    result
}

impl Browser {
    pub(super) fn execute_agent_action(
        &mut self,
        request: Execute,
        intent: Intent,
        registered: Registered,
        url: String,
        budget: Duration,
        cx: &mut Context<Self>,
    ) {
        let fence = request.fence;
        let origin = intent.origin.clone();
        if intent.access != Access::Control {
            submit_reply(
                &registered.client,
                &fence,
                rejected("browser_control_required"),
                cx,
            );
            return;
        }
        let action = match action_request(&request.tool, &request.arguments, &origin) {
            Ok(action) => action,
            Err(code) => {
                submit_reply(&registered.client, &fence, rejected(code), cx);
                return;
            }
        };
        if !self.action_ref_current(&action) {
            submit_reply(
                &registered.client,
                &fence,
                rejected("browser_stale_ref"),
                cx,
            );
            return;
        }
        if self.agent.action_in_flight.is_some() {
            submit_reply(
                &registered.client,
                &fence,
                rejected("browser_action_failed"),
                cx,
            );
            return;
        }
        let source = json!({"url":url,"origin":origin,"title":clip(&self.title, 512)});
        let token = Arc::new(AtomicBool::new(true));
        let mark = self.page_fence.location_revision();
        let until = Instant::now() + budget;
        let (receipt_tx, receipt_rx) = oneshot::channel();
        self.agent
            .pending
            .insert(fence.operation_id.clone(), (fence.clone(), token.clone()));
        self.agent.action_in_flight = Some(fence.operation_id.clone());
        let ack = registered.client.request(Method::Dispatch, json!(fence));
        let timer = cx.background_executor().timer(budget);
        let connected = registered.client.connection_fence();
        let revision = self.page_fence.location_token();
        let authorized = intent.token.clone();
        let operating = token.clone();
        let current = move |_: &executor::Fence| {
            Instant::now() < until
                && connected()
                && authorized.load(Ordering::Acquire)
                && operating.load(Ordering::Acquire)
                && revision.load(Ordering::Acquire) == mark
        };
        let action_fence = Self::executor_fence(&intent);
        cx.spawn(async move |this, cx| {
            let future = async {
                let ack = ack
                    .await
                    .ok()
                    .is_some_and(|reply| reply["accepted"] == true);
                if !ack {
                    return None;
                }
                let immediate = this
                    .update(cx, |browser, cx| {
                        if !current(&action_fence) || !browser.agent_scope_matches(&intent, cx) {
                            return None;
                        }
                        if !browser.action_ref_current(&action) {
                            return Some(rejected("browser_stale_ref"));
                        }
                        #[cfg(windows)]
                        {
                            if let ActionOperation::Navigate { url } = action {
                                let previous = source["url"].as_str().unwrap_or_default();
                                let same_document = fragment_only_change(previous, &url);
                                let started = browser
                                    .with_current_page(&intent.page, |view| view.load_url(&url));
                                return Some(if matches!(started, Some(Ok(()))) {
                                    completed(source, Some(!same_document))
                                } else {
                                    rejected("browser_navigation_rejected")
                                });
                            }
                            let Some((_, lease)) = &browser.agent.snapshot else {
                                return Some(rejected("browser_stale_ref"));
                            };
                            let action = ActionRequest {
                                lease: lease.clone(),
                                operation: action,
                            };
                            let started = browser.with_current_page(&intent.page, |view| {
                                executor::start_action(
                                    view,
                                    action_fence,
                                    current,
                                    action,
                                    move |reply| {
                                        let _ = receipt_tx.send(action_reply(reply, source));
                                    },
                                )
                            });
                            if !matches!(started, Some(Ok(()))) {
                                return Some(rejected("browser_action_failed"));
                            }
                        }
                        #[cfg(not(windows))]
                        let _ = (action, receipt_tx, source);
                        None
                    })
                    .ok()
                    .flatten();
                if immediate.is_some() {
                    return immediate;
                }
                receipt_rx.await.ok()
            };
            let receipt = match select(Box::pin(future), Box::pin(timer)).await {
                Either::Left((receipt, _)) => receipt,
                Either::Right(_) => None,
            };
            let _ = this.update(cx, |browser, cx| {
                if browser.agent.action_in_flight.as_deref() == Some(&fence.operation_id) {
                    browser.agent.action_in_flight = None;
                }
                if browser.agent.pending.remove(&fence.operation_id).is_none() {
                    return;
                }
                let valid = token.swap(false, Ordering::AcqRel);
                if let Some(receipt) = receipt
                    && valid
                    && Instant::now() < until
                    && browser.page_fence.location_revision() == mark
                    && browser.agent_scope_matches(&intent, cx)
                    && registered.client.is_connected()
                {
                    submit_reply(&registered.client, &fence, receipt, cx);
                }
            });
        })
        .detach();
    }

    fn action_ref_current(&self, action: &ActionOperation) -> bool {
        let reference = match action {
            ActionOperation::Navigate { .. } => return true,
            ActionOperation::Click { reference }
            | ActionOperation::Type { reference, .. }
            | ActionOperation::Hover { reference }
            | ActionOperation::PressKey { reference, .. }
            | ActionOperation::SelectOption { reference, .. } => reference,
        };
        self.agent
            .snapshot
            .as_ref()
            .is_some_and(|(revision, lease)| {
                *revision == self.page_fence.location_revision() && lease.references.contains(reference)
            })
    }
}

fn action_reply(reply: ActionReply, source: Value) -> Value {
    match reply {
        ActionReply::Completed => completed(source, None),
        ActionReply::Refused(reason) => rejected(match reason.as_str() {
            "stale_ref" => "browser_stale_ref",
            "cross_origin_navigation" => "browser_navigation_rejected",
            _ => "browser_action_failed",
        }),
        ActionReply::Failed(_) => {
            json!({"outcome":"outcome_unknown","code":"browser_outcome_unknown"})
        }
    }
}

fn fragment_only_change(previous: &str, next: &str) -> bool {
    let (Ok(mut previous), Ok(mut next)) = (url::Url::parse(previous), url::Url::parse(next))
    else {
        return false;
    };
    if previous.fragment() == next.fragment() {
        return false;
    }
    previous.set_fragment(None);
    next.set_fragment(None);
    previous == next
}

#[cfg(test)]
mod tests {
    use super::{action_request, fragment_only_change};
    use serde_json::json;

    #[test]
    fn navigation_is_limited_to_exact_http_origin_including_port() {
        let origin = "http://localhost:9000";
        for url in [
            "http://localhost:9001/",
            "https://localhost:9000/",
            "http://user@localhost:9000/",
            "file:///tmp/site.html",
        ] {
            assert!(
                action_request("browser_navigate", &json!({"url":url}), origin).is_err(),
                "{url}"
            );
        }
        assert!(
            action_request(
                "browser_navigate",
                &json!({"url":"http://localhost:9000/next"}),
                origin
            )
            .is_ok()
        );
        assert!(fragment_only_change(
            "http://localhost:9000/",
            "http://localhost:9000/#section"
        ));
        assert!(!fragment_only_change(
            "http://localhost:9000/",
            "http://localhost:9000/"
        ));
    }

    #[test]
    fn system_shortcuts_and_arbitrary_tools_are_rejected() {
        assert!(
            action_request(
                "browser_press_key",
                &json!({"ref":"r1","key":"Ctrl+L"}),
                "http://localhost"
            )
            .is_err()
        );
        assert!(action_request("browser_eval", &json!({"ref":"r1"}), "http://localhost").is_err());
        assert!(
            action_request(
                "browser_press_key",
                &json!({"ref":"r1","key":"Enter"}),
                "http://localhost"
            )
            .is_ok()
        );
    }
}
