export interface BrowserImage {
  bitmap: ImageBitmap;
  dispose(): void;
}
export interface BrowserImageScope {
  readonly signal: AbortSignal;
  load(uri: string, cancel: AbortSignal): Promise<BrowserImage>;
}
