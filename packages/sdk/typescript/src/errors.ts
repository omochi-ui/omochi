export class A2UIError extends Error {}
export class CapabilityError extends A2UIError {}
export class DeclarationError extends A2UIError {}
export class ProtocolError extends A2UIError {}

export function assertDeclarationSurfaceId(surfaceId: string): void {
  if (typeof surfaceId !== 'string' || surfaceId.length === 0)
    throw new DeclarationError('Surface ID must be a nonempty string');
}
