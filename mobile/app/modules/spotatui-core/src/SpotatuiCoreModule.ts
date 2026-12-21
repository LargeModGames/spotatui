import { NativeModule, requireNativeModule } from 'expo';

declare class SpotatuiCoreModule extends NativeModule<{}> {
  /** Starts the core once and resolves to its launch URL. */
  start(): Promise<string>;
  /** Storage that lives as long as the core, not as long as the JavaScript runtime. */
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  /**
   * Opens the Google sign-in page and hands its cookies to the core, never to JavaScript.
   * Resolves to false when the user closed the page.
   */
  signInToYouTubeMusic(): Promise<boolean>;
}

export default requireNativeModule<SpotatuiCoreModule>('SpotatuiCore');
