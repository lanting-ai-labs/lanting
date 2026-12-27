import { AudioPlayer } from "nsh";
import { Speech } from "nsh-extra";
import type { SpeechSession } from "nsh-extra";

import { synthesizeSpeech } from "./api";
import { voiceErrorMessage } from "./voice-text";

export { speakableText, voiceErrorMessage } from "./voice-text";

/** Whether on-device speech recognition is available on this platform. */
export async function speechAvailable(): Promise<boolean> {
  try {
    return await Speech.available();
  } catch {
    return false;
  }
}

export interface DictationHandlers {
  /** The microphone is on and the recognizer listens. */
  onStart?: () => void;
  /** The transcript so far; `isFinal` marks the last result of the session. */
  onTranscript?: (text: string, isFinal: boolean) => void;
  /** The session ended; `error` is a human-readable message when it failed. */
  onEnd?: (text: string, error: string | null) => void;
}

export interface Dictation {
  /** Asks the recognizer to finish and emit its final result. */
  stop: () => void;
  /** Ends the session at once and drops the pending result. */
  abort: () => void;
  /** Frees the session when the component goes away. */
  dispose: () => void;
}

/** Starts on-device dictation through NSH's `nsh-extra` speech module. */
export function startDictation(handlers: DictationHandlers, lang = "zh-CN"): Dictation {
  let session: SpeechSession | null = null;
  let finished = false;
  const finish = (text: string, error: string | null): void => {
    if (finished) return;
    finished = true;
    session = null;
    handlers.onEnd?.(text, error);
  };
  try {
    session = Speech.start({ lang, interim: true });
  } catch (error) {
    const message = error instanceof Error ? error.message : String(error);
    finish("", message);
    return { stop: () => {}, abort: () => {}, dispose: () => {} };
  }
  const active = session;
  active.on("start", () => handlers.onStart?.());
  active.on("result", (result) => handlers.onTranscript?.(result.text, result.isFinal));
  active.on("end", (end) => {
    const code = end.error ?? null;
    if (code && code !== "no-speech") finish(end.text, voiceErrorMessage(code));
    else finish(end.text, null);
  });
  return {
    stop: () => {
      if (!finished) active.stop();
    },
    abort: () => {
      if (!finished) active.abort();
    },
    dispose: () => {
      if (!finished) {
        try {
          active.abort();
        } catch {
          // The session may already have ended on its own.
        }
        finished = true;
        session = null;
      }
    },
  };
}

export interface SpeakOptions {
  sessionId?: string | null;
  voice?: string;
  onEnd?: () => void;
  onError?: (message: string) => void;
}

/** Plays synthesized speech through NSH's `AudioPlayer`, one clip at a time. */
export class SpeechPlayer {
  private player: AudioPlayer | null = null;
  private generation = 0;

  /** Fetches TTS audio and starts playback. */
  async speak(text: string, options: SpeakOptions = {}): Promise<void> {
    this.stop();
    const generation = ++this.generation;
    const clip = await synthesizeSpeech({
      text,
      voice: options.voice,
      sessionId: options.sessionId,
    });
    if (generation !== this.generation) return;
    const player = new AudioPlayer(clip.url);
    this.player = player;
    player.on("end", () => {
      if (this.player !== player) return;
      this.player = null;
      player.dispose();
      options.onEnd?.();
    });
    player.on("error", (error) => {
      if (this.player !== player) return;
      this.player = null;
      player.dispose();
      options.onError?.(error.message || "语音播放失败");
    });
    try {
      await player.play();
    } catch (error) {
      if (this.player === player) {
        this.player = null;
        player.dispose();
      }
      throw error;
    }
  }

  /** Stops the current clip, if any. */
  stop(): void {
    this.generation += 1;
    const player = this.player;
    this.player = null;
    if (!player) return;
    try {
      player.pause();
      player.dispose();
    } catch {
      // The player may already have ended and disposed itself.
    }
  }

  dispose(): void {
    this.stop();
  }
}
