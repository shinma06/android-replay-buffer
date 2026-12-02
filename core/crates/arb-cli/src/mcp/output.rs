//! MCP tool result envelopes and the negotiated representation of resource references.
use super::{resources::ResourceLink, version::ProtocolVersion};
use serde_json::{Value, json};

#[derive(Debug)]
pub(crate) struct ToolOutput {
    pub(crate) body: Value,
    image: Option<Value>,
    links: Option<Vec<ResourceLink>>,
}

impl ToolOutput {
    pub(super) const fn new(body: Value) -> Self {
        Self {
            body,
            image: None,
            links: None,
        }
    }
    pub(super) fn with_image(mut self, image: Value) -> Self {
        self.image = Some(image);
        self
    }
    pub(super) fn with_links(mut self, links: Vec<ResourceLink>) -> Self {
        self.links = Some(links);
        self
    }
    pub(super) fn add_link(&mut self, link: ResourceLink) {
        self.links.get_or_insert_with(Vec::new).push(link);
    }
    /// The negotiated result envelope. Revisions with `structuredContent` carry the body once
    /// there and a one-line English summary in `content[0].text`; older revisions carry the
    /// complete JSON text. Image and `resource_link` blocks follow in both cases.
    pub(super) fn result(mut self, tool: &str, version: ProtocolVersion) -> Value {
        if !version.supports_resource_link_block()
            && let Some(links) = &self.links
        {
            self.body["resource_links"] = json!(links);
        }
        super::english::project(&mut self.body);
        let concise = version.concise_text_with_structured_content();
        let text = if concise {
            super::summary::summarize_tool_result(tool, &self.body)
        } else {
            self.body.to_string()
        };
        let mut content = vec![text_block(&text)];
        content.extend(self.image);
        if version.supports_resource_link_block() {
            content.extend(self.links.iter().flatten().map(ResourceLink::block));
        }
        let mut result = json!({"isError":false,"content":content});
        if concise {
            result["structuredContent"] = self.body;
        }
        result
    }
}

fn text_block(text: &str) -> Value {
    json!({"type":"text","text":text})
}
pub(super) fn error(mut body: Value, version: ProtocolVersion) -> Value {
    super::english::project(&mut body);
    if version.concise_text_with_structured_content() {
        let text = super::summary::summarize_error(&body);
        json!({"isError":true,"content":[text_block(&text)],"structuredContent":body})
    } else {
        json!({"isError":true,"content":[text_block(&body.to_string())]})
    }
}
