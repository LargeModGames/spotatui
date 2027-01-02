import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { SIGNED_IN, SIGNED_OUT } from "../e2e/fixtures";
import type { Action } from "./bindings/Action";
import type { YouTubeMusicAccount } from "./bindings/YouTubeMusicAccount";
import { EN, ZH_HANS, ZH_HANT } from "./i18n";
import { byName, hostElements } from "./testTree";
import { AccountRow, SignInCard } from "./YouTubeMusic";

const SIGNING_IN = { ...SIGNED_OUT, signing_in: true };

const click = (
  part: typeof SignInCard | typeof AccountRow,
  account: YouTubeMusicAccount,
  name: string,
) => {
  const sent: Action[] = [];
  const Part = part;
  const button = byName(
    <Part account={account} send={(action) => sent.push(action)} />,
    name,
  );
  (button.props.onClick as () => void)();
  return sent;
};

const markup = (
  part: typeof SignInCard | typeof AccountRow,
  account: YouTubeMusicAccount,
  s = EN,
) => {
  const Part = part;
  return renderToStaticMarkup(<Part s={s} account={account} send={() => {}} />);
};

describe("the YouTube Music sign-in", () => {
  it("says what it does and what it risks before it starts", () => {
    for (const s of [EN, ZH_HANS, ZH_HANT])
      for (const part of [SignInCard, AccountRow]) {
        const html = markup(part, SIGNED_OUT, s);
        expect(html).toContain(s.youtube_music_sign_in_note);
        expect(html).toContain(s.youtube_music_risk_note);
        expect(html).toContain(s.youtube_music_no_sign_in_note);
      }
  });

  it("starts from the card and from Settings, and stops while it waits", () => {
    for (const part of [SignInCard, AccountRow]) {
      expect(click(part, SIGNED_OUT, "Sign in")).toEqual([
        { YouTubeMusic: "SignIn" },
      ]);
      expect(click(part, SIGNING_IN, "Cancel")).toEqual([
        { YouTubeMusic: "CancelSignIn" },
      ]);
      const waiting = markup(part, SIGNING_IN);
      expect(waiting).toContain(EN.youtube_music_signing_in);
      expect(waiting).not.toContain(">Sign in<");
    }
  });
});

describe("the YouTube Music account", () => {
  it("shows the name, the picture and the way out", () => {
    const html = markup(AccountRow, SIGNED_IN);
    expect(html).toContain(">Sam<");
    expect(html).toContain("YouTube Music · @sam");
    expect(html).toContain('src="https://yt3.example/sam"');
    expect(html).not.toContain(EN.youtube_music_risk_note);
    expect(click(AccountRow, SIGNED_IN, "Sign out")).toEqual([
      { YouTubeMusic: "SignOut" },
    ]);
  });

  it("goes by the service name until the channels arrive", () => {
    const html = markup(AccountRow, { ...SIGNED_IN, channels: [] });
    expect(html).toContain(">YouTube Music<");
    expect(html).not.toContain("<select");
  });

  it("changes the channel only when there is a choice", () => {
    const sent: Action[] = [];
    const select = hostElements(
      <AccountRow account={SIGNED_IN} send={(action) => sent.push(action)} />,
    ).find((element) => element.type === "select");
    expect(select?.props["aria-label"]).toBe("Channel");
    const change = select?.props.onChange as (event: unknown) => void;
    change({ currentTarget: { value: "brand" } });
    change({ currentTarget: { value: "" } });
    expect(sent).toEqual([
      { YouTubeMusic: { UseChannel: { id: "brand" } } },
      { YouTubeMusic: { UseChannel: { id: null } } },
    ]);
    const single = { ...SIGNED_IN, channels: SIGNED_IN.channels.slice(0, 1) };
    expect(markup(AccountRow, single)).not.toContain("<select");
  });
});
