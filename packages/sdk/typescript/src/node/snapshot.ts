import { A2uiSnapshot as SharedSnapshot } from '@omochi-ui/core';
import type { A2UIMessage } from '../types.js';

export class A2uiSnapshot {
  private readonly snapshot = new SharedSnapshot();

  apply(message: A2UIMessage): void {
    this.snapshot.apply(message);
  }
  messages(): A2UIMessage[] {
    return this.snapshot.messages() as A2UIMessage[];
  }
  version(surfaceId: string) {
    return this.snapshot.version(surfaceId);
  }
}
