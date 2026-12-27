pub mod data_path;
#[cfg(feature = "embedded")]
mod input_json;
#[doc(hidden)]
#[cfg(feature = "embedded")]
pub use input_json::checked_json;
#[cfg(feature = "embedded")]
mod components;
#[cfg(feature = "embedded")]
pub use components::*;
#[cfg(feature = "embedded")]
extern crate self as omochi_ui;
#[cfg(feature = "embedded")]
mod input;
#[cfg(feature = "embedded")]
pub use input::{
    ActionInput, AdaptedInput, Expr, ExpressionAdapter, Field, FieldsOnly, Input, IntoActionInput,
    MERGE_OBJECTS_CAPABILITY, Projection, SameValue, Variant, WholeValue, serialize_input_field,
};
#[cfg(feature = "embedded")]
pub use omochi_ui_macros::ActionInput;
#[cfg(feature = "embedded")]
mod app;
#[cfg(feature = "embedded")]
mod builder;
#[cfg(feature = "embedded")]
mod catalog;
mod error;
#[cfg(feature = "embedded")]
mod ir;
#[cfg(feature = "runtime")]
mod local_server;
#[cfg(feature = "embedded")]
mod reconcile;
mod snapshot;
#[cfg(feature = "runtime")]
mod transport;
#[cfg(feature = "embedded")]
mod v1;
mod validation_pattern;
#[cfg(feature = "embedded")]
pub use v1::BASIC_V1;
#[doc(hidden)]
pub use validation_pattern::web_pattern;
#[cfg(feature = "embedded")]
mod wire;

#[cfg(feature = "embedded")]
pub use app::{ActionContext, App, Runtime};
#[cfg(feature = "embedded")]
pub use builder::{
    ActionCall, ActionHandle, ButtonOptions, CheckBoxOptions, ChoicePickerOptions,
    DateTimeInputOptions, ImageOptions, LayoutOptions, ListOptions, Local, ModelBinding,
    STANDARD_CATALOG, SliderOptions, Tab, TextFieldOptions, TextOptions, Ui,
};
#[cfg(feature = "embedded")]
pub use catalog::*;
pub use error::{Error, Result};
#[cfg(feature = "embedded")]
pub use ir::{Declaration, JsonObject, LocalDeclaration, Node, Slot};
#[cfg(feature = "runtime")]
pub use local_server::{
    LocalEndpoint, LocalServerOptions, LocalServerTransport, omochi_runtime_root,
    prepare_omochi_runtime_root, validate_service_id,
};
#[cfg(feature = "embedded")]
pub use reconcile::Reconciler;
pub use snapshot::{A2uiSnapshot, SnapshotCursor};
#[cfg(feature = "runtime")]
pub use transport::{CallbackTransport, StdioTransport, Transport};
#[cfg(feature = "embedded")]
pub use wire::{PROTOCOL_VERSION, WireVersion};

#[cfg(feature = "runtime")]
pub mod resources;
#[cfg(feature = "runtime")]
pub use resources::ResourceRegistry;

#[cfg(feature = "embedded")]
pub type Binding<T> = ModelBinding<T>;

fn valid_identifier(value: &str) -> bool {
    let mut chars = value.chars();
    chars
        .next()
        .is_some_and(|c| c == '_' || unicode_ident::is_xid_start(c))
        && chars.all(unicode_ident::is_xid_continue)
}

fn valid_metadata(value: &serde_json::Value) -> bool {
    value.as_object().is_some_and(|o| {
        o.iter().all(|(k, v)| {
            k == "extensions"
                && v.as_object()
                    .is_some_and(|extensions| extensions.keys().all(|key| valid_identifier(key)))
        })
    })
}
