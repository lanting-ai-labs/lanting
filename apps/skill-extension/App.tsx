/**
 * Signed NSH extension package for lanting skill UIs.
 *
 * The host passes its capability-scoped extension API to `activate`. Skill
 * packages cannot add native code or widen the host's capabilities.
 */
export default function activate(api: unknown): void {
  const registry = globalThis as typeof globalThis & {
    __lantingSkillExtensionApi?: unknown;
  };
  registry.__lantingSkillExtensionApi = api;
}
