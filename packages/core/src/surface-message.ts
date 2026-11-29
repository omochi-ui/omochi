/** Surface id carriers in the four A2UI v0.9 server messages. */
export const SERVER_SURFACE_KEYS = [
  'createSurface',
  'updateComponents',
  'updateDataModel',
  'deleteSurface',
] as const;

/** Validate surface operations before sending or retaining them for replay. */
export function assertMessageSurfaceId(message: object): void {
  const envelope = message as Record<string, unknown>;
  for (const key of SERVER_SURFACE_KEYS) {
    if (!Object.hasOwn(envelope, key)) continue;
    const body = envelope[key];
    if (
      !body ||
      typeof body !== 'object' ||
      !('surfaceId' in body) ||
      typeof body.surfaceId !== 'string' ||
      body.surfaceId.length === 0
    )
      throw new Error('Surface ID must be a nonempty string');
  }
}

export function ownComponentType(
  value?: Record<string, unknown>,
): string | undefined {
  if (
    value &&
    Object.hasOwn(value, 'component') &&
    typeof value.component === 'string'
  )
    return value.component;
}

/** Retain the type needed to replay a v0.9 replacement as a new definition. */
export function withComponentType(
  component: Record<string, unknown>,
  previous: Record<string, unknown> | undefined,
): Record<string, unknown> {
  if (!Object.hasOwn(component, 'component')) {
    const type = ownComponentType(previous);
    if (type !== undefined) return { ...component, component: type };
  }
  return component;
}
