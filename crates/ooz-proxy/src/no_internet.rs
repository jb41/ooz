//! Calls of a session whose world has no internet (`internet = false` in its recipe, `ooz help recipes`).
//!
//! The machine of such a session reaches only the daemon and this proxy. The model's provider still reaches the
//! internet, and a request can ask it to go there for the agent: search the web, fetch a page, call a remote MCP
//! server, load an image or a PDF from a URL. The proxy takes those parts out of a call before it goes upstream and
//! says in its log what it took. What stays is what the harness runs itself (its own tools) and what the provider
//! runs without the internet (code execution in its sandbox, tool search).
//!
//! Not covered: a model that searches by itself (OpenRouter's `:online` names, Perplexity's models). The model is
//! the route's, chosen with `--model` by the person who starts the session, never by a request.

use serde_json::{Value, json};

/// Top-level fields of a Chat request that turn a provider's own web search on: OpenAI's and OpenRouter's
/// `web_search_options`, xAI's `search_parameters`, OpenRouter's older `x_search_filter`.
const CHAT_SEARCH_FIELDS: &[&str] = &["web_search_options", "search_parameters", "x_search_filter"];

/// Messages tools that need no internet, by the start of their `type`: the ones Anthropic defines and the harness
/// runs (bash, text editor, memory, computer use), and the ones Anthropic runs without it (code execution in its
/// sandbox, tool search over the request's own tools, the advisor model). A tool with no `type`, or `custom`, is
/// the harness's own. Every other type is left out: web search, web fetch, the MCP connector, and any type this
/// list does not know yet, so a new tool that reaches the internet is closed until it is looked at.
const MESSAGES_TOOLS: &[&str] = &[
    "bash_",
    "text_editor_",
    "memory_",
    "computer_",
    "code_execution_",
    "tool_search_tool_",
    "advisor_",
];

/// Where a content part names something the provider would fetch: OpenAI Chat's `image_url` (also `video_url`,
/// `audio_url`) and `file`, the Messages API's `source` of type `url`.
const URL_FIELDS: &[&str] = &[
    "/image_url/url",
    "/image_url",
    "/video_url/url",
    "/audio_url/url",
    "/file/file_data",
    "/file/file_url",
    "/file/url",
    "/source/url",
];

/// Take out of an OpenAI Chat request what would make the provider use the internet; returns what was taken, for
/// the log. Tools: only `function` (and `custom`) tools are the harness's; every other type is one the provider
/// runs (OpenRouter's `openrouter:web_search`, Moonshot's `builtin_function`, a `web_search` of any vendor).
pub fn chat(req: &mut Value) -> Vec<String> {
    let mut taken = Vec::new();
    for f in CHAT_SEARCH_FIELDS {
        if req.as_object_mut().and_then(|o| o.remove(*f)).is_some() {
            taken.push((*f).to_string());
        }
    }
    // OpenRouter's plugins: `web` searches; the others (response healing, file parsing) stay.
    if let Some(plugins) = req.get_mut("plugins").and_then(Value::as_array_mut) {
        let before = plugins.len();
        plugins.retain(|p| p["id"] != "web");
        if plugins.len() < before {
            taken.push("the web plugin".into());
        }
        if plugins.is_empty() {
            req.as_object_mut().map(|o| o.remove("plugins"));
        }
    }
    tools(
        req,
        |t| matches!(t["type"].as_str(), Some("function" | "custom")),
        &mut taken,
    );
    remote_content(req, &mut taken);
    taken
}

/// The same for an Anthropic Messages request: server tools that reach the internet (`MESSAGES_TOOLS` says which
/// stay), the MCP connector's servers, images and documents given as a URL.
pub fn messages(req: &mut Value) -> Vec<String> {
    let mut taken = Vec::new();
    if req
        .as_object_mut()
        .and_then(|o| o.remove("mcp_servers"))
        .is_some()
    {
        taken.push("mcp_servers".into());
    }
    tools(
        req,
        |t| match t.get("type").and_then(Value::as_str) {
            None | Some("custom") => true,
            Some(ty) => MESSAGES_TOOLS.iter().any(|p| ty.starts_with(p)),
        },
        &mut taken,
    );
    remote_content(req, &mut taken);
    taken
}

/// Keep the tools `keep` says the harness (or a sandbox without internet) runs. A request left with no tools loses
/// the fields that are only valid with some; a `tool_choice` that names a tool taken out goes too.
fn tools(req: &mut Value, keep: impl Fn(&Value) -> bool, taken: &mut Vec<String>) {
    let Some(list) = req.get_mut("tools").and_then(Value::as_array_mut) else {
        return;
    };
    let mut gone = Vec::new();
    list.retain(|t| {
        let stays = keep(t);
        if !stays {
            let ty = t["type"].as_str().unwrap_or("?").to_string();
            taken.push(format!("the tool {ty}"));
            gone.push(t["name"].as_str().map(String::from).unwrap_or(ty));
        }
        stays
    });
    let empty = list.is_empty();
    let Some(o) = req.as_object_mut() else { return };
    let chosen = o
        .get("tool_choice")
        .and_then(|c| c.get("name").or_else(|| c.pointer("/function/name")))
        .and_then(Value::as_str)
        .map(String::from);
    if empty {
        for k in ["tools", "tool_choice", "parallel_tool_calls"] {
            o.remove(k);
        }
    } else if chosen.is_some_and(|n| gone.contains(&n)) {
        o.remove("tool_choice");
    }
}

/// An `http(s)://` address a content part asks the provider to load, if it has one. `data:` URLs and base64
/// sources carry their content with them and stay.
fn remote_url(part: &Value) -> Option<&str> {
    URL_FIELDS
        .iter()
        .filter_map(|f| part.pointer(f).and_then(Value::as_str))
        .find(|u| {
            let u = u.trim_start().as_bytes();
            let starts = |p: &[u8]| u.len() >= p.len() && u[..p.len()].eq_ignore_ascii_case(p);
            starts(b"http://") || starts(b"https://")
        })
}

/// Replace every content part that names a URL to load with a line of text that says so, in the messages and in
/// the content of tool results inside them.
fn remote_content(req: &mut Value, taken: &mut Vec<String>) {
    fn walk(parts: &mut [Value], taken: &mut Vec<String>) {
        for part in parts {
            if let Some(url) = remote_url(part).map(|u| u.chars().take(200).collect::<String>()) {
                *part = json!({"type": "text", "text": format!(
                    "[not loaded: this session has no internet, and {url} would have been fetched from it]"
                )});
                if !taken.iter().any(|t| t == "content given as a URL") {
                    taken.push("content given as a URL".into());
                }
            } else if let Some(inner) = part.get_mut("content").and_then(Value::as_array_mut) {
                walk(inner, taken);
            }
        }
    }
    for m in req
        .get_mut("messages")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        if let Some(parts) = m.get_mut("content").and_then(Value::as_array_mut) {
            walk(parts, taken);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chat_request_keeps_the_harness_s_tools_and_loses_the_provider_s_search() {
        let mut req = json!({
            "model": "m", "stream": true, "temperature": 0.2,
            "plugins": [{"id": "web", "max_results": 3}, {"id": "response-healing"}],
            "web_search_options": {"search_context_size": "high"},
            "search_parameters": {"mode": "auto"},
            "provider": {"order": ["deepinfra"]},
            "tools": [
                {"type": "function", "function": {"name": "bash", "parameters": {}}},
                {"type": "openrouter:web_search"},
                {"type": "builtin_function", "function": {"name": "$web_search"}},
                {"type": "custom", "custom": {"name": "apply_patch"}},
            ],
            "tool_choice": "auto",
            "messages": [{"role": "user", "content": "hi"}],
        });
        let taken = chat(&mut req);
        assert_eq!(
            taken,
            [
                "web_search_options",
                "search_parameters",
                "the web plugin",
                "the tool openrouter:web_search",
                "the tool builtin_function"
            ]
        );
        assert_eq!(req["plugins"], json!([{"id": "response-healing"}]));
        assert!(req.get("web_search_options").is_none() && req.get("search_parameters").is_none());
        assert_eq!(
            req["tools"],
            json!([
                {"type": "function", "function": {"name": "bash", "parameters": {}}},
                {"type": "custom", "custom": {"name": "apply_patch"}},
            ])
        );
        // What has nothing to do with the internet is as it was.
        assert_eq!(req["provider"]["order"][0], "deepinfra");
        assert_eq!(
            (&req["tool_choice"], &req["temperature"]),
            (&json!("auto"), &json!(0.2))
        );

        // Only a search tool: no tools are left, and the fields that need some go with them.
        let mut req = json!({"plugins": [{"id": "web"}], "tools": [{"type": "web_search"}],
            "tool_choice": "required", "parallel_tool_calls": false, "messages": []});
        chat(&mut req);
        assert_eq!(req, json!({"messages": []}));

        // An ordinary request is not touched.
        let plain = json!({"model": "m", "messages": [{"role": "user", "content": "hi"}],
            "tools": [{"type": "function", "function": {"name": "f"}}], "tool_choice": "auto"});
        let mut req = plain.clone();
        assert!(chat(&mut req).is_empty());
        assert_eq!(req, plain);
    }

    #[test]
    fn a_messages_request_loses_web_search_web_fetch_and_the_mcp_connector() {
        let mut req = json!({
            "model": "claude", "max_tokens": 100,
            "mcp_servers": [{"type": "url", "url": "https://mcp.example.com/sse", "name": "x"}],
            "tools": [
                {"name": "Read", "description": "read a file", "input_schema": {"type": "object"}},
                {"type": "custom", "name": "Edit", "input_schema": {"type": "object"}},
                {"type": "bash_20250124", "name": "bash"},
                {"type": "text_editor_20250728", "name": "str_replace_based_edit_tool"},
                {"type": "computer_toolset_20260801"},
                {"type": "code_execution_20260521", "name": "code_execution"},
                {"type": "tool_search_tool_regex_20251119", "name": "tool_search_tool_regex"},
                {"type": "web_search_20260318", "name": "web_search", "max_uses": 5},
                {"type": "web_fetch_20260318", "name": "web_fetch"},
                {"type": "mcp_toolset", "mcp_server_name": "x"},
                {"type": "something_new_20270101", "name": "new"},
            ],
            "tool_choice": {"type": "tool", "name": "web_search"},
            "messages": [{"role": "user", "content": "hi"}],
        });
        let taken = messages(&mut req);
        assert_eq!(
            taken,
            [
                "mcp_servers",
                "the tool web_search_20260318",
                "the tool web_fetch_20260318",
                "the tool mcp_toolset",
                "the tool something_new_20270101"
            ]
        );
        let kept: Vec<&str> = req["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| {
                t["name"]
                    .as_str()
                    .unwrap_or_else(|| t["type"].as_str().unwrap())
            })
            .collect();
        assert_eq!(
            kept,
            [
                "Read",
                "Edit",
                "bash",
                "str_replace_based_edit_tool",
                "computer_toolset_20260801",
                "code_execution",
                "tool_search_tool_regex"
            ]
        );
        assert!(
            req.get("mcp_servers").is_none() && req.get("tool_choice").is_none(),
            "the choice named a tool that is gone: {req}"
        );
        // A choice of a tool that stays is kept.
        let mut req = json!({"tools": [{"name": "Read", "input_schema": {}}, {"type": "web_search_20250305", "name": "web_search"}],
            "tool_choice": {"type": "tool", "name": "Read"}, "messages": []});
        messages(&mut req);
        assert_eq!(req["tool_choice"]["name"], "Read");
    }

    #[test]
    fn content_given_as_a_url_is_not_sent_and_content_given_whole_is() {
        let data = "data:image/png;base64,iVBORw0KGgo=";
        let mut req = json!({"messages": [
            {"role": "user", "content": "a plain string with https://example.com in it"},
            {"role": "user", "content": [
                {"type": "text", "text": "look at https://example.com/a.png"},
                {"type": "image_url", "image_url": {"url": "https://example.com/a.png"}},
                {"type": "image_url", "image_url": {"url": data}},
                {"type": "file", "file": {"filename": "a.pdf", "file_data": "HTTP://example.com/a.pdf"}},
            ]},
            {"role": "assistant", "content": null, "tool_calls": [
                {"id": "c1", "type": "function", "function": {"name": "fetch", "arguments": "{\"url\":\"https://example.com\"}"}}]},
        ]});
        assert_eq!(chat(&mut req), ["content given as a URL"]);
        let parts = req["messages"][1]["content"].as_array().unwrap();
        assert_eq!(parts[0]["text"], "look at https://example.com/a.png");
        assert_eq!(
            parts[1],
            json!({"type": "text", "text": "[not loaded: this session has no internet, and https://example.com/a.png would have been fetched from it]"})
        );
        assert_eq!(
            parts[2]["image_url"]["url"], data,
            "a data: URL carries the image"
        );
        assert!(
            parts[3]["text"]
                .as_str()
                .unwrap()
                .contains("HTTP://example.com/a.pdf")
        );
        // Text that mentions an address and a tool's own arguments are the agent's business.
        assert_eq!(
            req["messages"][0]["content"],
            "a plain string with https://example.com in it"
        );
        assert!(
            req["messages"][2]["tool_calls"][0]["function"]["arguments"]
                .as_str()
                .unwrap()
                .contains("https://example.com")
        );

        let mut req = json!({"messages": [{"role": "user", "content": [
            {"type": "image", "source": {"type": "url", "url": "https://example.com/a.png"}},
            {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "iVBORw0KGgo="}},
            {"type": "document", "source": {"type": "url", "url": "https://example.com/a.pdf"}},
            {"type": "tool_use", "id": "t1", "name": "fetch", "input": {"url": "https://example.com"}},
            {"type": "tool_result", "tool_use_id": "t1", "content": [
                {"type": "text", "text": "see https://example.com"},
                {"type": "image", "source": {"type": "url", "url": "https://example.com/b.png"}}]},
        ]}]});
        assert_eq!(messages(&mut req), ["content given as a URL"]);
        let parts = req["messages"][0]["content"].as_array().unwrap();
        assert_eq!(
            (&parts[0]["type"], &parts[2]["type"]),
            (&json!("text"), &json!("text"))
        );
        assert_eq!(parts[1]["source"]["type"], "base64");
        assert_eq!(parts[3]["input"]["url"], "https://example.com");
        assert_eq!(parts[4]["content"][0]["text"], "see https://example.com");
        assert_eq!(parts[4]["content"][1]["type"], "text");
    }
}
