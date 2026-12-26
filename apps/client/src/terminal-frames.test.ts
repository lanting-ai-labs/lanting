import { expect, test } from "nsh/test";

import {
  TERMINAL_EXIT_FRAME,
  TERMINAL_RESIZE_FRAME,
  TERMINAL_STDIN_FRAME,
  TERMINAL_STDOUT_FRAME,
  TERMINAL_STDOUT_TEXT,
} from "./computer-fixtures";
import {
  decodeBase64,
  decodeStdoutText,
  decodeTerminalFrame,
  encodeResizeFrame,
  encodeStdinFrame,
  encodeTerminalFrame,
} from "./terminal-frames";

test("终端帧编解码：base64 与 resize 参数往返", () => {
  // stdin: text -> UTF-8 -> base64, and back.
  const stdin = encodeStdinFrame("ls\r");
  expect(stdin).toEqual({ type: "stdin", data: "bHMN" });
  expect(encodeTerminalFrame(stdin)).toBe(TERMINAL_STDIN_FRAME);
  expect(new TextDecoder().decode(decodeBase64(stdin.data))).toBe("ls\r");
  expect(decodeTerminalFrame(TERMINAL_STDIN_FRAME)).toEqual(stdin);

  // stdout: base64 bytes -> text, the bytes the terminal shows.
  const stdout = decodeTerminalFrame(TERMINAL_STDOUT_FRAME);
  expect(stdout?.type).toBe("stdout");
  if (stdout?.type === "stdout") {
    expect(decodeStdoutText(stdout.data)).toBe(TERMINAL_STDOUT_TEXT);
    expect(Array.from(decodeBase64(stdout.data))).toEqual([104, 101, 108, 108, 111, 13, 10]);
  }

  // resize: cols/rows round-trip, rounded and clamped to at least 1.
  const resize = encodeResizeFrame(120.4, 39.6);
  expect(resize).toEqual({ type: "resize", cols: 120, rows: 40 });
  expect(encodeTerminalFrame(resize)).toBe(TERMINAL_RESIZE_FRAME);
  expect(decodeTerminalFrame(TERMINAL_RESIZE_FRAME)).toEqual({
    type: "resize",
    cols: 120,
    rows: 40,
  });
  expect(encodeResizeFrame(0, -3)).toEqual({ type: "resize", cols: 1, rows: 1 });

  // exit and malformed frames.
  expect(decodeTerminalFrame(TERMINAL_EXIT_FRAME)).toEqual({
    type: "exit",
    code: 0,
    signal: null,
  });
  expect(decodeTerminalFrame("not json")).toBeNull();
  expect(decodeTerminalFrame('{"type":"resize","cols":"wide"}')).toBeNull();
});

test("SGR 鼠标上报序列按原始字节透传到 stdin 帧", () => {
  const sequence = "\u001b[<0;24;12M\u001b[<0;24;12m";
  const frame = encodeStdinFrame(sequence);
  expect(frame.type).toBe("stdin");
  expect(new TextDecoder().decode(decodeBase64(frame.data))).toBe(sequence);
});
