export { BASIC_V1 } from './v1.js';
export { Action, App, Runtime } from './app.js';
export { Local, STANDARD_CATALOG, UI } from './builder.js';
export type { ModelBinding } from './builder.js';
export { BASIC_CATALOG } from './catalog.js';
export type * from './catalog.js';
export {
  A2UIError,
  CapabilityError,
  DeclarationError,
  ProtocolError,
} from './errors.js';
export { Reconciler } from './reconcile.js';
export { CallbackTransport, WebSocketTransport } from './transport.js';
export type {
  A2UIMessage,
  WireVersion,
  ActionCall,
  ActionContext,
  ActionHandler,
  TypedActionContext,
  Declaration,
  JsonObject,
  ReadonlyJsonObject,
  ReadonlyJsonValue,
  JsonValue,
  NodeIR,
  SlotIR,
  LocalDeclaration,
  LocalValueExpression,
  View,
} from './types.js';
export type { Transport, WebSocketLike } from './transport.js';

export { ResourceRegistry } from './resources.js';

export { Schema, schema } from './schema.js';
export type { Infer } from './schema.js';
export { Expr, mergeObjects, MERGE_OBJECTS_CAPABILITY } from './expression.js';
export type { InputExpr } from './expression.js';

export type { ModelBinding as Binding } from './builder.js';

export type { ResourceStore } from './resources.js';
