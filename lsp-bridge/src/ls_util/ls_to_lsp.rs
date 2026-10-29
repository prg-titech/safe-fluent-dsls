use std::mem;

use auto_lsp::lsp_types;
use tower_lsp_server::ls_types;

pub fn convert_change_event(
    value: ls_types::TextDocumentContentChangeEvent,
) -> lsp_types::TextDocumentContentChangeEvent {
    unsafe { mem::transmute(value) }
}
