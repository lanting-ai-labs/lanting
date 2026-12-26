import { platform, Text, View } from "nsh";
import type { Accessor } from "nsh";
import { Button } from "nsh/base";
import { Icon, TabBar, isAvailable } from "nsh/mobile";
import type { TabIcon } from "nsh/mobile";

export type MobileSection = "sessions" | "chat" | "settings";

const SECTIONS: MobileSection[] = ["sessions", "chat", "settings"];

const SECTION_TITLES: Record<MobileSection, string> = {
  sessions: "会话",
  chat: "对话",
  settings: "设置",
};

const IOS_SYMBOLS: Record<MobileSection, string> = {
  sessions: "list.bullet",
  chat: "bubble.left.and.bubble.right",
  settings: "gearshape",
};

const ANDROID_SVGS: Record<MobileSection, string> = {
  sessions:
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M4 6h16M4 12h16M4 18h10" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round"/></svg>',
  chat:
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path d="M4 5h16v11H9l-5 4z" fill="none" stroke="#000" stroke-width="2" stroke-linejoin="round"/></svg>',
  settings:
    '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="3" fill="none" stroke="#000" stroke-width="2"/><path d="M12 2v3M12 19v3M2 12h3M19 12h3M5 5l2 2M17 17l2 2M19 5l-2 2M7 17l-2 2" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round"/></svg>',
};

/**
 * iOS and Android get the system tab bar; other narrow surfaces (a phone
 * browser, a narrow desktop window) have none, so they draw the same three
 * sections as buttons instead.
 */
const usesSystemTabBar = isAvailable && (platform.os === "ios" || platform.os === "android");

function tabIcon(section: MobileSection): TabIcon {
  const symbol = platform.select({
    ios: IOS_SYMBOLS[section],
    android: ANDROID_SVGS[section],
    default: ANDROID_SVGS[section],
  });
  const value = symbol ?? ANDROID_SVGS[section];
  return value.startsWith("<svg") ? Icon({ svg: value }) : Icon({ symbol: value });
}

export function MobileTabs(props: {
  section: Accessor<MobileSection>;
  onChange: (section: MobileSection) => void;
}) {
  const selectedIndex = (): number => {
    const index = SECTIONS.indexOf(props.section());
    return index < 0 ? 0 : index;
  };

  const items = () =>
    SECTIONS.map((section) => ({ title: SECTION_TITLES[section], icon: tabIcon(section) }));

  return (
    <If
      when={usesSystemTabBar}
      else={
        <View
          testID="mobile-tabs"
          class="flex-row items-center border-t border-border bg-background"
          style={{ paddingBottom: "env(safe-area-inset-bottom)" }}
        >
          <Each of={SECTIONS} key={(section) => section}>
            {(section) => (
              <Button
                testID={`tab-${section()}`}
                onPress={() => props.onChange(section())}
                class={
                  props.section() === section()
                    ? "flex-1 items-center bg-primary/10 py-2.5"
                    : "flex-1 items-center py-2.5 active:bg-muted"
                }
              >
                <Text
                  class={
                    props.section() === section()
                      ? "text-sm font-medium text-primary"
                      : "text-sm text-muted-foreground"
                  }
                >
                  {SECTION_TITLES[section()]}
                </Text>
              </Button>
            )}
          </Each>
        </View>
      }
    >
      <TabBar
        testID="tab-bar"
        items={items()}
        selectedIndex={selectedIndex()}
        onChange={({ index }) => {
          const next = SECTIONS[index];
          if (next) props.onChange(next);
        }}
      />
    </If>
  );
}
