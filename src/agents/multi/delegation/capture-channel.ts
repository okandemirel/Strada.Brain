import type { IChannelAdapter } from "../../../channels/channel.interface.js";

/**
 * Minimal IChannelAdapter that captures sub-agent output instead of sending
 * it to a real channel. The Orchestrator calls channel.sendText/sendMarkdown
 * with the final response, and CaptureChannel records it.
 */
export class CaptureChannel implements IChannelAdapter {
  readonly name = "capture";
  private captured = "";

  async connect(): Promise<void> {
    /* no-op */
  }
  async disconnect(): Promise<void> {
    /* no-op */
  }
  isHealthy(): boolean {
    return true;
  }
  onMessage(): void {
    /* no-op */
  }
  async sendText(_chatId: string, text: string): Promise<void> {
    this.captured += (this.captured ? "\n" : "") + text;
  }
  async sendMarkdown(_chatId: string, markdown: string): Promise<void> {
    this.captured += (this.captured ? "\n" : "") + markdown;
  }

  getLastResponse(): string {
    return this.captured;
  }
}
