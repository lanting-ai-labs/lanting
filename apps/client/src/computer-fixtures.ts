/**
 * Real M3 cloud-computer payloads, mirroring the shapes the gateway returns
 * for `/computers` and the `computerd` terminal frames tunneled over
 * `GET /computers/{id}/terminal`:
 * - `Computer` = `{id,name,state,image,cpu_limit,memory_mb,expires_at,created_at}`
 * - the `409 computer_quota_exceeded` error body from `POST /computers`
 * - JSON terminal frames whose byte fields are base64
 *
 * All ids are the zero UUID with a distinct suffix so nothing here points at
 * a real tenant, device or person.
 */
import type { Computer } from "./api";

export const COMPUTER_ID = "00000000-0000-0000-0000-0000000001a1";
export const COMPUTER_ID_SUSPENDED = "00000000-0000-0000-0000-0000000001a2";
export const COMPUTER_ID_CREATED = "00000000-0000-0000-0000-0000000001a3";

const CREATED_AT = "2023-11-14T22:13:20Z";
const EXPIRES_AT = "2023-11-15T22:13:20Z";

export const COMPUTER_READY: Computer = {
  id: COMPUTER_ID,
  name: "dev-box",
  state: "ready",
  image: "ubuntu-24.04",
  cpu_limit: 2,
  memory_mb: 4096,
  expires_at: EXPIRES_AT,
  created_at: CREATED_AT,
};

export const COMPUTER_SUSPENDED: Computer = {
  id: COMPUTER_ID_SUSPENDED,
  name: "build-box",
  state: "suspended",
  image: "ubuntu-24.04",
  cpu_limit: 4,
  memory_mb: 8192,
  expires_at: EXPIRES_AT,
  created_at: CREATED_AT,
};

/** A freshly created machine, as `POST /computers` returns it (201). */
export const COMPUTER_CREATED: Computer = {
  id: COMPUTER_ID_CREATED,
  name: "new-box",
  state: "provisioning",
  image: "ubuntu-24.04",
  cpu_limit: 4,
  memory_mb: 8192,
  expires_at: EXPIRES_AT,
  created_at: CREATED_AT,
};

export const COMPUTERS: Computer[] = [COMPUTER_READY, COMPUTER_SUSPENDED];

/** `409 {"code":"computer_quota_exceeded"}` from `POST /computers`. */
export const COMPUTER_QUOTA_EXCEEDED_BODY = {
  code: "computer_quota_exceeded",
  message: "computer quota of 2 machines reached",
};

/** `computerd` frames as the gateway forwards them over the terminal WS. */
export const TERMINAL_STDOUT_FRAME = '{"type":"stdout","data":"aGVsbG8NCg=="}';
export const TERMINAL_EXIT_FRAME = '{"type":"exit","code":0}';
/** `{"type":"stdin","data":"bHMN"}` is the base64 of `ls\r`. */
export const TERMINAL_STDIN_FRAME = '{"type":"stdin","data":"bHMN"}';
export const TERMINAL_RESIZE_FRAME = '{"type":"resize","cols":120,"rows":40}';
export const TERMINAL_STDOUT_TEXT = "hello\r\n";
