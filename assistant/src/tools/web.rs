//! Web search (`Tavily` -> `SearXNG` -> keyless `DuckDuckGo` HTML) and SSRF-guarded
//! HTML-to-CommonMark webpage scraping, plus `signal_topic_change`.

use crate::tools::{json_schema_for, summarize_line, AgentTool, ToolExecContext, ToolOutput};
use reqwest::Client;
use schemars::JsonSchema;
use scraper::{ElementRef, Html, Node, Selector};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::future::Future;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::pin::Pin;
use std::time::Duration;
use url::Url;

const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";

#[derive(Debug, Clone)]
pub struct WebResearchConfig {
    pub brave_api_key: Option<String>,
    pub tavily_api_key: Option<String>,
    pub searxng_url: Option<String>,
    pub timeout: Duration,
    pub max_scrape_chars: usize,
    /// Keep `false` by default so untrusted peers in weaves cannot trigger SSRF against LAN/localhost.
    pub allow_private_hosts: bool,
}

impl Default for WebResearchConfig {
    fn default() -> Self {
        Self {
            brave_api_key: std::env::var("BRAVE_API_KEY")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            tavily_api_key: std::env::var("TAVILY_API_KEY")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            searxng_url: std::env::var("SEARXNG_URL")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            timeout: Duration::from_secs(15),
            max_scrape_chars: 16_000,
            allow_private_hosts: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SearchHit {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

#[derive(Clone)]
pub struct WebClient {
    cfg: WebResearchConfig,
    http: Client,
}

impl WebClient {
    pub fn new(cfg: WebResearchConfig) -> Result<Self, String> {
        let http = Client::builder()
            .timeout(cfg.timeout)
            .user_agent(USER_AGENT)
            .redirect(reqwest::redirect::Policy::limited(5))
            .build()
            .map_err(|e| format!("failed to build web HTTP client: {e}"))?;
        Ok(Self { cfg, http })
    }

    pub fn config(&self) -> &WebResearchConfig {
        &self.cfg
    }

    pub async fn search(&self, query: &str, max_results: usize) -> Result<Vec<SearchHit>, String> {
        let clean_q = query.trim();
        if clean_q.is_empty() {
            return Err("search query cannot be empty".to_string());
        }
        let limit = max_results.clamp(1, 12);

        // 1. Brave Search API if configured (matches legacy mybot server config)
        if let Some(ref key) = self.cfg.brave_api_key {
            match self.search_brave(key, clean_q, limit).await {
                Ok(hits) if !hits.is_empty() => return Ok(hits),
                Ok(_) => {}
                Err(e) => {
                    eprintln!("Brave search warning (falling back): {e}");
                }
            }
        }

        // 2. Tavily Search API if configured
        if let Some(ref key) = self.cfg.tavily_api_key {
            match self.search_tavily(key, clean_q, limit).await {
                Ok(hits) if !hits.is_empty() => return Ok(hits),
                Ok(_) => {}
                Err(e) => {
                    eprintln!("Tavily search warning (falling back): {e}");
                }
            }
        }

        // 2. Self-hosted SearXNG JSON API if configured
        if let Some(ref base) = self.cfg.searxng_url {
            match self.search_searxng(base, clean_q, limit).await {
                Ok(hits) if !hits.is_empty() => return Ok(hits),
                Ok(_) => {}
                Err(e) => {
                    eprintln!("SearXNG search warning (falling back): {e}");
                }
            }
        }

        // 3. Keyless DuckDuckGo HTML fallback
        self.search_duckduckgo_html(clean_q, limit).await
    }

    async fn search_brave(
        &self,
        api_key: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<SearchHit>, String> {
        let count_s = limit.clamp(1, 20).to_string();
        let resp = self
            .http
            .get("https://api.search.brave.com/res/v1/web/search")
            .header("Accept", "application/json")
            .header("X-Subscription-Token", api_key)
            .query(&[
                ("q", query),
                ("count", count_s.as_str()),
                ("text_decorations", "false"),
            ])
            .send()
            .await
            .map_err(|e| format!("Brave Search HTTP error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("Brave Search HTTP {}", resp.status()));
        }
        let val: Value = resp
            .json()
            .await
            .map_err(|e| format!("Brave Search JSON parse error: {e}"))?;
        let mut hits = Vec::new();
        if let Some(arr) = val
            .get("web")
            .and_then(|w| w.get("results"))
            .and_then(Value::as_array)
        {
            for r in arr.iter().take(limit) {
                let Some(url) = r.get("url").and_then(Value::as_str) else {
                    continue;
                };
                let title = r
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or(url)
                    .trim()
                    .to_string();
                let snippet = r
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                hits.push(SearchHit {
                    title,
                    url: url.to_string(),
                    snippet,
                });
            }
        }
        Ok(hits)
    }

    async fn search_tavily(
        &self,
        api_key: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<SearchHit>, String> {
        let resp = self
            .http
            .post("https://api.tavily.com/search")
            .json(&json!({
                "api_key": api_key,
                "query": query,
                "search_depth": "basic",
                "max_results": limit,
            }))
            .send()
            .await
            .map_err(|e| format!("Tavily HTTP error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("Tavily HTTP {}", resp.status()));
        }
        let val: Value = resp
            .json()
            .await
            .map_err(|e| format!("Tavily JSON parse error: {e}"))?;
        let mut hits = Vec::new();
        if let Some(arr) = val.get("results").and_then(Value::as_array) {
            for r in arr.iter().take(limit) {
                let Some(url) = r.get("url").and_then(Value::as_str) else {
                    continue;
                };
                let title = r
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or(url)
                    .trim()
                    .to_string();
                let snippet = r
                    .get("content")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                hits.push(SearchHit {
                    title,
                    url: url.to_string(),
                    snippet,
                });
            }
        }
        Ok(hits)
    }

    async fn search_searxng(
        &self,
        base_url: &str,
        query: &str,
        limit: usize,
    ) -> Result<Vec<SearchHit>, String> {
        let root = base_url.trim_end_matches('/');
        let search_url = if root.ends_with("/search") {
            root.to_string()
        } else {
            format!("{root}/search")
        };
        let resp = self
            .http
            .get(&search_url)
            .query(&[("q", query), ("format", "json")])
            .send()
            .await
            .map_err(|e| format!("SearXNG HTTP error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("SearXNG HTTP {}", resp.status()));
        }
        let val: Value = resp
            .json()
            .await
            .map_err(|e| format!("SearXNG JSON error: {e}"))?;
        let mut hits = Vec::new();
        if let Some(arr) = val.get("results").and_then(Value::as_array) {
            for r in arr.iter().take(limit) {
                let Some(url) = r.get("url").and_then(Value::as_str) else {
                    continue;
                };
                let title = r
                    .get("title")
                    .and_then(Value::as_str)
                    .unwrap_or(url)
                    .trim()
                    .to_string();
                let snippet = r
                    .get("content")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                hits.push(SearchHit {
                    title,
                    url: url.to_string(),
                    snippet,
                });
            }
        }
        Ok(hits)
    }

    async fn search_duckduckgo_html(
        &self,
        query: &str,
        limit: usize,
    ) -> Result<Vec<SearchHit>, String> {
        let resp = self
            .http
            .post("https://html.duckduckgo.com/html/")
            .form(&[("q", query)])
            .send()
            .await
            .map_err(|e| format!("DuckDuckGo search error: {e}"))?;
        let status = resp.status();
        let html = resp
            .text()
            .await
            .map_err(|e| format!("DuckDuckGo read error: {e}"))?;
        if !status.is_success() {
            return Err(format!("DuckDuckGo HTTP {status}"));
        }
        if looks_like_bot_challenge(&html) {
            return Err("Search provider gated by anti-bot challenge; configure TAVILY_API_KEY or SEARXNG_URL.".to_string());
        }
        Ok(parse_duckduckgo_html(&html, limit))
    }

    pub async fn scrape(&self, raw_url: &str) -> Result<String, String> {
        let validated = validate_scrape_url(raw_url, self.cfg.allow_private_hosts)?;

        // 1. Try Tavily Extract API first when configured
        if let Some(ref key) = self.cfg.tavily_api_key {
            if let Ok(extracted) = self.extract_tavily(key, validated.as_str()).await {
                if !extracted.trim().is_empty() {
                    return Ok(truncate_chars(&extracted, self.cfg.max_scrape_chars));
                }
            }
        }

        // 2. Direct HTTP fetch + anti-bot gate check + clean CommonMark extraction
        let resp = self
            .http
            .get(validated.clone())
            .send()
            .await
            .map_err(|e| format!("Scrape request failed for {validated}: {e}"))?;

        // Re-check final redirected URL against SSRF rules!
        validate_scrape_url(resp.url().as_str(), self.cfg.allow_private_hosts)?;

        let status = resp.status();
        if !status.is_success() {
            return Err(format!(
                "HTTP {} ({})",
                status.as_u16(),
                status.canonical_reason().unwrap_or("error")
            ));
        }
        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        let body = resp
            .text()
            .await
            .map_err(|e| format!("Failed reading response body: {e}"))?;

        if looks_like_bot_challenge(&body) {
            return Err("Blocked by anti-bot / CAPTCHA gate on target page.".to_string());
        }

        let extracted = if content_type.contains("text/plain")
            || content_type.contains("text/markdown")
            || content_type.contains("application/json")
        {
            body.trim().to_string()
        } else {
            html_to_clean_markdown(&body, Some(&validated))
        };

        if extracted.is_empty() {
            return Err("Page downloaded, but no readable main text was found (page may be empty or client-rendered JS).".to_string());
        }
        Ok(truncate_chars(&extracted, self.cfg.max_scrape_chars))
    }

    async fn extract_tavily(&self, api_key: &str, url: &str) -> Result<String, String> {
        let resp = self
            .http
            .post("https://api.tavily.com/extract")
            .json(&json!({
                "api_key": api_key,
                "urls": [url],
            }))
            .send()
            .await
            .map_err(|e| format!("Tavily extract HTTP error: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("Tavily extract HTTP {}", resp.status()));
        }
        let val: Value = resp
            .json()
            .await
            .map_err(|e| format!("Tavily extract JSON error: {e}"))?;
        let text = val
            .get("results")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(|r| r.get("raw_content").or_else(|| r.get("content")))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        Ok(text)
    }
}

pub fn validate_scrape_url(raw: &str, allow_private: bool) -> Result<Url, String> {
    let parsed = Url::parse(raw.trim()).map_err(|e| format!("Invalid URL '{raw}': {e}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!(
            "Unsupported URL scheme '{}' (only http/https allowed)",
            parsed.scheme()
        ));
    }
    let Some(host_str) = parsed.host_str() else {
        return Err("URL is missing a host".to_string());
    };
    if !allow_private && is_private_or_local_host(host_str) {
        return Err(format!(
            "Refusing to scrape local or private network host '{host_str}'"
        ));
    }
    Ok(parsed)
}

fn is_private_or_local_host(host: &str) -> bool {
    let lower = host.trim_matches(|c| c == '[' || c == ']').to_ascii_lowercase();
    if lower == "localhost"
        || lower.ends_with(".localhost")
        || lower.ends_with(".local")
        || lower.ends_with(".internal")
        || lower == "server"
    {
        return true;
    }
    if let Ok(ip) = lower.parse::<IpAddr>() {
        return match ip {
            IpAddr::V4(v4) => is_non_public_v4(v4),
            IpAddr::V6(v6) => is_non_public_v6(v6),
        };
    }
    false
}

fn is_non_public_v4(ip: Ipv4Addr) -> bool {
    ip.is_private()
        || ip.is_loopback()
        || ip.is_link_local()
        || ip.is_broadcast()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (ip.octets()[0] == 100 && (ip.octets()[1] & 0b1100_0000) == 0b0100_0000) // CGNAT 100.64/10
}

fn is_non_public_v6(ip: Ipv6Addr) -> bool {
    ip.is_loopback()
        || ip.is_unspecified()
        || ip.is_multicast()
        || (ip.segments()[0] & 0xfe00) == 0xfc00 // fc00::/7 unique local
        || (ip.segments()[0] & 0xffc0) == 0xfe80 // fe80::/10 link-local
}

fn looks_like_bot_challenge(html: &str) -> bool {
    if html.len() > 40_000 {
        return false;
    }
    let lower = html.to_ascii_lowercase();
    lower.contains("please complete the security check")
        || lower.contains("verify you are human")
        || (lower.contains("cf-turnstile") && lower.contains("challenge-platform"))
        || (lower.contains("g-recaptcha") && lower.contains("unusual traffic"))
}

pub fn parse_duckduckgo_html(html: &str, limit: usize) -> Vec<SearchHit> {
    let doc = Html::parse_document(html);
    let result_sel = Selector::parse(".result, .web-result").unwrap();
    let link_sel = Selector::parse("a.result__a, h2 a").unwrap();
    let snippet_sel = Selector::parse(".result__snippet, a.result__snippet").unwrap();

    let mut hits = Vec::new();
    for res_el in doc.select(&result_sel) {
        if hits.len() >= limit {
            break;
        }
        let Some(a_el) = res_el.select(&link_sel).next() else {
            continue;
        };
        let Some(raw_href) = a_el.value().attr("href") else {
            continue;
        };
        let url = unwrap_ddg_href(raw_href);
        if !url.starts_with("http://") && !url.starts_with("https://") {
            continue;
        }
        let title = collapse_ws(&a_el.text().collect::<Vec<_>>().join(" "));
        if title.is_empty() {
            continue;
        }
        let snippet = res_el
            .select(&snippet_sel)
            .next()
            .map(|s| collapse_ws(&s.text().collect::<Vec<_>>().join(" ")))
            .unwrap_or_default();
        hits.push(SearchHit {
            title,
            url,
            snippet,
        });
    }
    hits
}

fn unwrap_ddg_href(href: &str) -> String {
    let full = if href.starts_with("//") {
        format!("https:{href}")
    } else if href.starts_with('/') {
        format!("https://duckduckgo.com{href}")
    } else {
        href.to_string()
    };
    if let Ok(u) = Url::parse(&full) {
        for (k, v) in u.query_pairs() {
            if k == "uddg" && !v.is_empty() {
                return v.into_owned();
            }
        }
    }
    full
}

/// Converts an HTML document into clean, readable CommonMark (headings, paragraphs,
/// lists, code blocks, blockquotes, links, and tables), stripping boilerplate tags.
pub fn html_to_clean_markdown(html: &str, base_url: Option<&Url>) -> String {
    let doc = Html::parse_document(html);
    let article_sel = Selector::parse("article").unwrap();
    let main_sel = Selector::parse("main, [role='main']").unwrap();
    let body_sel = Selector::parse("body").unwrap();

    let root = doc
        .select(&article_sel)
        .find(|el| el.text().map(str::len).sum::<usize>() > 200)
        .or_else(|| {
            doc.select(&main_sel)
                .find(|el| el.text().map(str::len).sum::<usize>() > 200)
        })
        .or_else(|| doc.select(&body_sel).next());

    let mut out = String::new();
    if let Some(title_sel) = Selector::parse("head > title").ok() {
        if let Some(t_el) = doc.select(&title_sel).next() {
            let t = collapse_ws(&t_el.text().collect::<Vec<_>>().join(" "));
            if !t.is_empty() {
                out.push_str("# ");
                out.push_str(&t);
                out.push_str("\n\n");
            }
        }
    }

    if let Some(el) = root {
        render_element_md(el, base_url, &mut out, 0);
    } else {
        for child in doc.root_element().children() {
            if let Some(child_el) = ElementRef::wrap(child) {
                render_element_md(child_el, base_url, &mut out, 0);
            }
        }
    }

    normalize_markdown_newlines(&out)
}

fn is_ignored_tag(tag: &str) -> bool {
    matches!(
        tag,
        "script"
            | "style"
            | "noscript"
            | "svg"
            | "canvas"
            | "iframe"
            | "nav"
            | "footer"
            | "aside"
            | "form"
            | "button"
            | "head"
    )
}

fn render_element_md(el: ElementRef<'_>, base_url: Option<&Url>, out: &mut String, list_depth: usize) {
    let tag = el.value().name();
    if is_ignored_tag(tag) {
        return;
    }
    if el.value().attr("aria-hidden") == Some("true") || el.value().attr("hidden").is_some() {
        return;
    }

    match tag {
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let level = tag[1..].parse::<usize>().unwrap_or(2).clamp(1, 6);
            let txt = collapse_ws(&collect_inline_md(el, base_url));
            if !txt.is_empty() {
                ensure_blank_line(out);
                out.push_str(&"#".repeat(level));
                out.push(' ');
                out.push_str(&txt);
                out.push_str("\n\n");
            }
        }
        "p" => {
            let txt = collapse_ws(&collect_inline_md(el, base_url));
            if !txt.is_empty() {
                ensure_blank_line(out);
                out.push_str(&txt);
                out.push_str("\n\n");
            }
        }
        "pre" => {
            let raw = el.text().collect::<Vec<_>>().join("");
            let trimmed = raw.trim_matches('\n');
            if !trimmed.trim().is_empty() {
                ensure_blank_line(out);
                out.push_str("```\n");
                out.push_str(trimmed);
                out.push_str("\n```\n\n");
            }
        }
        "blockquote" => {
            let mut inner = String::new();
            render_children_md(el, base_url, &mut inner, list_depth);
            let clean = normalize_markdown_newlines(&inner);
            if !clean.is_empty() {
                ensure_blank_line(out);
                for line in clean.lines() {
                    out.push_str("> ");
                    out.push_str(line);
                    out.push('\n');
                }
                out.push('\n');
            }
        }
        "ul" | "ol" => {
            ensure_newline(out);
            let ordered = tag == "ol";
            let mut idx = 1usize;
            for child in el.children() {
                let Some(li) = ElementRef::wrap(child) else {
                    continue;
                };
                if li.value().name() != "li" {
                    continue;
                }
                let indent = "  ".repeat(list_depth);
                let bullet = if ordered {
                    let s = format!("{idx}. ");
                    idx += 1;
                    s
                } else {
                    "- ".to_string()
                };
                let item_txt = collapse_ws(&collect_inline_without_nested_lists(li, base_url));
                if !item_txt.is_empty() {
                    out.push_str(&indent);
                    out.push_str(&bullet);
                    out.push_str(&item_txt);
                    out.push('\n');
                }
                for sub in li.children() {
                    if let Some(sub_el) = ElementRef::wrap(sub) {
                        if matches!(sub_el.value().name(), "ul" | "ol") {
                            render_element_md(sub_el, base_url, out, list_depth + 1);
                        }
                    }
                }
            }
            out.push('\n');
        }
        "table" => {
            render_table_md(el, base_url, out);
        }
        "br" => {
            out.push('\n');
        }
        "hr" => {
            ensure_blank_line(out);
            out.push_str("---\n\n");
        }
        _ => {
            render_children_md(el, base_url, out, list_depth);
        }
    }
}

fn render_children_md(
    el: ElementRef<'_>,
    base_url: Option<&Url>,
    out: &mut String,
    list_depth: usize,
) {
    for child in el.children() {
        match child.value() {
            Node::Text(t) => {
                let s = collapse_ws(t);
                if !s.is_empty() {
                    if !out.is_empty() && !out.ends_with('\n') && !out.ends_with(' ') {
                        out.push(' ');
                    }
                    out.push_str(&s);
                }
            }
            Node::Element(_) => {
                if let Some(c_el) = ElementRef::wrap(child) {
                    let name = c_el.value().name();
                    if matches!(name, "a" | "code" | "strong" | "b" | "em" | "i" | "span") {
                        let inl = collect_inline_md(c_el, base_url);
                        let clean = collapse_ws(&inl);
                        if !clean.is_empty() {
                            if !out.is_empty() && !out.ends_with('\n') && !out.ends_with(' ') {
                                out.push(' ');
                            }
                            out.push_str(&clean);
                        }
                    } else {
                        render_element_md(c_el, base_url, out, list_depth);
                    }
                }
            }
            _ => {}
        }
    }
}

fn collect_inline_without_nested_lists(el: ElementRef<'_>, base_url: Option<&Url>) -> String {
    let mut s = String::new();
    for child in el.children() {
        match child.value() {
            Node::Text(t) => {
                s.push(' ');
                s.push_str(t);
            }
            Node::Element(_) => {
                if let Some(c_el) = ElementRef::wrap(child) {
                    if !matches!(c_el.value().name(), "ul" | "ol") && !is_ignored_tag(c_el.value().name()) {
                        s.push(' ');
                        s.push_str(&collect_inline_md(c_el, base_url));
                    }
                }
            }
            _ => {}
        }
    }
    s
}

fn collect_inline_md(el: ElementRef<'_>, base_url: Option<&Url>) -> String {
    let tag = el.value().name();
    if is_ignored_tag(tag) {
        return String::new();
    }
    match tag {
        "a" => {
            let label = collapse_ws(&el.text().collect::<Vec<_>>().join(" "));
            if label.is_empty() {
                return String::new();
            }
            if let Some(href) = el.value().attr("href") {
                let resolved = base_url
                    .and_then(|b| b.join(href).ok())
                    .map(|u| u.to_string())
                    .unwrap_or_else(|| href.to_string());
                if resolved.starts_with("http://") || resolved.starts_with("https://") {
                    return format!("[{label}]({resolved})");
                }
            }
            label
        }
        "code" => {
            let txt = collapse_ws(&el.text().collect::<Vec<_>>().join(" "));
            if txt.is_empty() {
                String::new()
            } else {
                format!("`{txt}`")
            }
        }
        "strong" | "b" => {
            let txt = collapse_ws(&el.text().collect::<Vec<_>>().join(" "));
            if txt.is_empty() {
                String::new()
            } else {
                format!("**{txt}**")
            }
        }
        "em" | "i" => {
            let txt = collapse_ws(&el.text().collect::<Vec<_>>().join(" "));
            if txt.is_empty() {
                String::new()
            } else {
                format!("*{txt}*")
            }
        }
        _ => {
            let mut acc = String::new();
            for child in el.children() {
                match child.value() {
                    Node::Text(t) => {
                        acc.push(' ');
                        acc.push_str(t);
                    }
                    Node::Element(_) => {
                        if let Some(c_el) = ElementRef::wrap(child) {
                            acc.push(' ');
                            acc.push_str(&collect_inline_md(c_el, base_url));
                        }
                    }
                    _ => {}
                }
            }
            acc
        }
    }
}

fn render_table_md(table: ElementRef<'_>, base_url: Option<&Url>, out: &mut String) {
    let tr_sel = Selector::parse("tr").unwrap();
    let cell_sel = Selector::parse("th, td").unwrap();
    let mut rows: Vec<Vec<String>> = Vec::new();
    for tr in table.select(&tr_sel) {
        let cells: Vec<String> = tr
            .select(&cell_sel)
            .map(|c| {
                collapse_ws(&collect_inline_md(c, base_url))
                    .replace('|', "\\|")
            })
            .collect();
        if cells.iter().any(|c| !c.is_empty()) {
            rows.push(cells);
        }
    }
    if rows.is_empty() {
        return;
    }
    let width = rows.iter().map(Vec::len).max().unwrap_or(0);
    if width == 0 {
        return;
    }
    ensure_blank_line(out);
    for (idx, row) in rows.iter().enumerate() {
        out.push('|');
        for col in 0..width {
            out.push(' ');
            out.push_str(row.get(col).map(String::as_str).unwrap_or(""));
            out.push_str(" |");
        }
        out.push('\n');
        if idx == 0 {
            out.push('|');
            for _ in 0..width {
                out.push_str(" --- |");
            }
            out.push('\n');
        }
    }
    out.push('\n');
}

fn ensure_newline(out: &mut String) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

fn ensure_blank_line(out: &mut String) {
    if out.is_empty() {
        return;
    }
    if !out.ends_with('\n') {
        out.push_str("\n\n");
    } else if !out.ends_with("\n\n") {
        out.push('\n');
    }
}

fn collapse_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn normalize_markdown_newlines(s: &str) -> String {
    let mut lines_out = Vec::new();
    let mut blank_run = 0usize;
    for line in s.lines() {
        let trimmed_end = line.trim_end();
        if trimmed_end.is_empty() {
            blank_run += 1;
            if blank_run <= 1 && !lines_out.is_empty() {
                lines_out.push(String::new());
            }
        } else {
            blank_run = 0;
            lines_out.push(trimmed_end.to_string());
        }
    }
    lines_out.join("\n").trim().to_string()
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        return s.to_string();
    }
    let head: String = s.chars().take(max_chars).collect();
    format!("{head}\n\n... [truncated at {max_chars} chars]")
}

// ---------------------------------------------------------------------------
// AgentTool implementations
// ---------------------------------------------------------------------------

pub struct WebSearchTool {
    client: WebClient,
}

impl WebSearchTool {
    pub fn new(client: WebClient) -> Self {
        Self { client }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct WebSearchArgs {
    /// Web search query keywords or phrase.
    pub query: String,
    /// Maximum number of results to return (default 6, max 12).
    #[serde(default = "default_search_limit")]
    pub max_results: usize,
}

fn default_search_limit() -> usize {
    6
}

impl AgentTool for WebSearchTool {
    fn name(&self) -> &str {
        "web_search"
    }

    fn description(&self) -> &str {
        "Searches the web and returns ranked page titles, canonical URLs, and snippets. Follow up by calling `scrape_webpage` in parallel on the most promising URLs."
    }

    fn parameters_schema(&self) -> Value {
        json_schema_for::<WebSearchArgs>()
    }

    fn call<'a>(
        &'a self,
        ctx: &'a ToolExecContext,
        _call_id: &'a str,
        args: Value,
    ) -> Pin<Box<dyn Future<Output = Result<ToolOutput, String>> + Send + 'a>> {
        Box::pin(async move {
            let parsed: WebSearchArgs = serde_json::from_value(args)
                .map_err(|e| format!("invalid web_search arguments: {e}"))?;
            let (used, max) = ctx.budget.try_consume_search()?;
            let hits = self
                .client
                .search(&parsed.query, parsed.max_results)
                .await?;
            if hits.is_empty() {
                return Ok(ToolOutput {
                    content: format!(
                        "No search results found for '{}' (search {used}/{max}).",
                        parsed.query
                    ),
                    preview: Some(format!("0 hits for '{}'", parsed.query)),
                    topic_change: None,
                    child_run_id: None,
                });
            }
            let mut formatted = format!(
                "Search results for '{}' (search budget {used}/{max}):\n\n",
                parsed.query
            );
            for (idx, h) in hits.iter().enumerate() {
                formatted.push_str(&format!(
                    "{}. [{}]({})\n   {}\n",
                    idx + 1,
                    h.title,
                    h.url,
                    h.snippet
                ));
            }
            Ok(ToolOutput {
                content: formatted,
                preview: Some(format!("{} results for '{}'", hits.len(), parsed.query)),
                topic_change: None,
                child_run_id: None,
            })
        })
    }
}

pub struct ScrapeWebpageTool {
    client: WebClient,
}

impl ScrapeWebpageTool {
    pub fn new(client: WebClient) -> Self {
        Self { client }
    }
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ScrapeWebpageArgs {
    /// Exact HTTP(S) URL copied verbatim from the user's message or `web_search` results. Never invent URLs.
    pub url: String,
}

impl AgentTool for ScrapeWebpageTool {
    fn name(&self) -> &str {
        "scrape_webpage"
    }

    fn description(&self) -> &str {
        "Downloads a webpage and extracts its main article text, links, and tables as clean Markdown. Only call with exact URLs from the user or `web_search`."
    }

    fn parameters_schema(&self) -> Value {
        json_schema_for::<ScrapeWebpageArgs>()
    }

    fn call<'a>(
        &'a self,
        ctx: &'a ToolExecContext,
        _call_id: &'a str,
        args: Value,
    ) -> Pin<Box<dyn Future<Output = Result<ToolOutput, String>> + Send + 'a>> {
        Box::pin(async move {
            let parsed: ScrapeWebpageArgs = serde_json::from_value(args)
                .map_err(|e| format!("invalid scrape_webpage arguments: {e}"))?;
            // Validate URL before consuming budget
            validate_scrape_url(&parsed.url, self.client.config().allow_private_hosts)?;
            let (used, max) = ctx.budget.try_consume_scrape()?;
            let markdown = self.client.scrape(&parsed.url).await?;
            let chars = markdown.chars().count();
            Ok(ToolOutput {
                content: format!(
                    "Source URL: {}\n(scrape budget {used}/{max})\n\n{}",
                    parsed.url, markdown
                ),
                preview: Some(format!("Extracted {chars} chars from {}", parsed.url)),
                topic_change: None,
                child_run_id: None,
            })
        })
    }
}

pub struct TopicChangeTool;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct TopicChangeArgs {
    /// Concise 3-6 word title for the completely new conversation topic (e.g. "Solar Inverter Sizing").
    #[serde(alias = "subject")]
    pub topic: String,
}

impl AgentTool for TopicChangeTool {
    fn name(&self) -> &str {
        "signal_topic_change"
    }

    fn description(&self) -> &str {
        "Call ONLY when the user makes a hard pivot to a completely unrelated subject (e.g. from Rust coding to gardening) so Subverse can file the new discussion under a clean scoped topic card."
    }

    fn parameters_schema(&self) -> Value {
        json_schema_for::<TopicChangeArgs>()
    }

    fn allow_at_depth(&self, depth: u32, _max_depth: u32) -> bool {
        depth == 0
    }

    fn call<'a>(
        &'a self,
        _ctx: &'a ToolExecContext,
        _call_id: &'a str,
        args: Value,
    ) -> Pin<Box<dyn Future<Output = Result<ToolOutput, String>> + Send + 'a>> {
        Box::pin(async move {
            let parsed: TopicChangeArgs = serde_json::from_value(args)
                .map_err(|e| format!("invalid signal_topic_change arguments: {e}"))?;
            let clean = summarize_line(parsed.topic.trim(), 60);
            if clean.is_empty() {
                return Err("topic title cannot be empty".to_string());
            }
            Ok(ToolOutput {
                content: format!("Opened new Subverse topic scope: '{clean}'."),
                preview: Some(format!("Topic scope: {clean}")),
                topic_change: Some(clean),
                child_run_id: None,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_ssrf_to_private_and_loopback_hosts() {
        assert!(validate_scrape_url("https://rust-lang.org/learn", false).is_ok());
        assert!(validate_scrape_url("http://127.0.0.1:8080/v1/models", false).is_err());
        assert!(validate_scrape_url("http://localhost:8123", false).is_err());
        assert!(validate_scrape_url("http://192.168.11.20:8123/api", false).is_err());
        assert!(validate_scrape_url("http://10.0.0.5/secret", false).is_err());
        assert!(validate_scrape_url("http://[::1]:8080", false).is_err());
        assert!(validate_scrape_url("file:///etc/passwd", false).is_err());
    }

    #[test]
    fn converts_html_articles_links_and_tables_to_markdown() {
        let html = r#"
        <html>
          <head><title>Subverse Spec</title><script>evil()</script></head>
          <body>
            <nav><a href="/home">Home</a></nav>
            <article>
              <h2>Overview</h2>
              <p>Built on <a href="/p2p">libp2p</a> and <code>kcats</code>. Padding text so article selector exceeds two hundred characters easily for testing extraction quality across realistic web pages with multiple sentences and structured tables.</p>
              <table>
                <tr><th>Layer</th><th>Crate</th></tr>
                <tr><td>Graph</td><td>graph_store</td></tr>
              </table>
            </article>
            <footer>Copyright</footer>
          </body>
        </html>
        "#;
        let base = Url::parse("https://example.org/docs/").unwrap();
        let md = html_to_clean_markdown(html, Some(&base));
        assert!(md.contains("# Subverse Spec"), "got:\n{md}");
        assert!(md.contains("## Overview"), "got:\n{md}");
        assert!(
            md.contains("[libp2p](https://example.org/p2p)"),
            "got:\n{md}"
        );
        assert!(md.contains("`kcats`"), "got:\n{md}");
        assert!(md.contains("| Layer | Crate |"), "got:\n{md}");
        assert!(md.contains("| Graph | graph_store |"), "got:\n{md}");
        assert!(!md.contains("evil()"));
        assert!(!md.contains("Copyright"));
    }

    #[test]
    fn parses_duckduckgo_html_and_unwraps_uddg_redirects() {
        let ddg = r#"
        <div class="result">
          <h2 class="result__title">
            <a class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fdoc.rust-lang.org%2Fbook%2F&amp;rut=123">The Rust Programming Language</a>
          </h2>
          <a class="result__snippet">Official book on ownership and lifetimes.</a>
        </div>
        "#;
        let hits = parse_duckduckgo_html(ddg, 5);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].title, "The Rust Programming Language");
        assert_eq!(hits[0].url, "https://doc.rust-lang.org/book/");
        assert!(hits[0].snippet.contains("ownership"));
    }
}
