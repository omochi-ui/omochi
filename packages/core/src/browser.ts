// Browser-safe graph only: do not re-export the Node transport entry point.
export type { V1Message as A2uiMessage } from './a2ui-snapshot.js';
export type { V1Client as A2uiClientMessage } from './client-frame.js';
export type CreateSurfaceMessage = Extract<
  import('./a2ui-snapshot.js').V1Message,
  { createSurface: unknown }
>;
export * from './browser-session.js';
export * from './service-id.js';
export { identifier as a2uiIdentifier } from './xid.js';
export * from './prefix.js';
export * from './data-path.js';
export * from './json-size.js';
export * from './data-patch.js';
export { validCheckPattern } from './validation-pattern.js';
export * from './gateway-v4.js';

export * from './resource-protocol.js';
export {
  assertMessageSurfaceId,
  withComponentType,
  ownComponentType,
} from './surface-message.js';
export { isV1Client, type V1Client } from './client-frame.js';
export {
  A2uiSnapshot,
  parseSurfaceMessage,
  validateCatalog,
  basicCatalog,
  validateBasicTree,
  basicCallKind,
  basicArgumentRole,
  booleanArgument,
  numberArgument,
  isNonConditionCall,
  validIndex,
  validMetadata,
  validateReplayDepth,
  validateTemplatePaths,
  orderTemplateComponents,
  templateUpdatesCommute,
  basicChildren,
  mergePath,
  validateTemplateDataUpdates,
  type ParsedSurfaceMessage,
  type V1Message,
} from './a2ui-snapshot.js';

export { updateOwnedV1Model } from './data-model.js';
