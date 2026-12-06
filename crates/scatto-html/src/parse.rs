use std::cell::Cell;

use ego_tree::{NodeId, iter::Edge};
use html5ever::TokenizerResult;
use html5ever::tokenizer::{BufferQueue, Token, TokenSink, TokenSinkResult, Tokenizer};
use html5ever::tree_builder::{TreeBuilder, TreeBuilderOpts, TreeSink};
use scraper::{Html, HtmlTreeSink};

use crate::HtmlError;

const MAX_INPUT_BYTES: usize = 1024 * 1024;
const MAX_NODES: usize = 16_384;
pub(crate) const MAX_DEPTH: usize = 128;

pub(crate) fn parse(source: &str) -> Result<Html, HtmlError> {
    if source.len() > MAX_INPUT_BYTES {
        return Err(HtmlError::InputLimit);
    }
    let tree = TreeBuilder::new(
        HtmlTreeSink::new(Html::new_document()),
        TreeBuilderOpts {
            scripting_enabled: false,
            ..Default::default()
        },
    );
    let tokenizer = Tokenizer::new(
        BoundedTree {
            tree,
            exhausted: Cell::new(false),
            feeding: Cell::new(true),
        },
        Default::default(),
    );
    let queue = BufferQueue::default();
    queue.push_back(source.into());
    loop {
        let step = tokenizer.feed(&queue);
        if tokenizer.sink.exhausted.get() {
            return Err(HtmlError::NodeLimit);
        }
        if matches!(step, TokenizerResult::Done) {
            break;
        }
        // Script suspension needs no action for inert parsing. Encoding
        // indicators cannot reinterpret a caller-supplied UTF-8 String.
    }
    tokenizer.sink.feeding.set(false);
    tokenizer.end();
    if tokenizer.sink.exhausted.get() {
        return Err(HtmlError::NodeLimit);
    }
    let html = tokenizer.sink.tree.sink.finish();
    let mut depth = 0;
    for edge in html.tree.root().traverse() {
        match edge {
            Edge::Open(_) => {
                if depth > MAX_DEPTH {
                    return Err(HtmlError::DepthLimit);
                }
                depth += 1;
            }
            Edge::Close(_) => depth -= 1,
        }
    }
    Ok(html)
}

// Checks the actual arena size, including detached nodes. The library's tree
// builder can allocate several nodes for one token during HTML error recovery.
struct BoundedTree {
    tree: TreeBuilder<NodeId, HtmlTreeSink>,
    exhausted: Cell<bool>,
    feeding: Cell<bool>,
}

impl TokenSink for BoundedTree {
    type Handle = NodeId;

    fn process_token(&self, token: Token, line: u64) -> TokenSinkResult<NodeId> {
        if self.exhausted.get() {
            return TokenSinkResult::Continue;
        }
        let status = self.tree.process_token(token, line);
        if self.tree.sink.0.borrow().tree.nodes().len() > MAX_NODES {
            self.exhausted.set(true);
            // Yield back to the driver immediately. At EOF the tokenizer's
            // end protocol does not support suspension, so discard this result.
            return if self.feeding.get() {
                TokenSinkResult::Script(self.tree.sink.get_document())
            } else {
                TokenSinkResult::Continue
            };
        }
        status
    }

    fn adjusted_current_node_present_but_not_in_html_namespace(&self) -> bool {
        self.tree
            .adjusted_current_node_present_but_not_in_html_namespace()
    }

    fn end(&self) {
        self.tree.end();
    }
}
