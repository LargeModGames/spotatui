import { EN, type GuiStrings, sourceLabel } from "./i18n";
import { selectedChannel } from "./accountModel";
import type { Action } from "./bindings/Action";
import type { YouTubeMusicAccount } from "./bindings/YouTubeMusicAccount";
import { Cover } from "./ui";
import "./YouTubeMusic.css";

interface AccountProps {
  s?: GuiStrings;
  account: YouTubeMusicAccount;
  send: (action: Action) => void;
}

/** What the sign-in does and risks; while the browser window is open, what to do there. */
function SignInNotes({
  s,
  account,
}: {
  s: GuiStrings;
  account: YouTubeMusicAccount;
}) {
  if (account.signing_in)
    return <p role="status">{s.youtube_music_signing_in}</p>;
  return (
    <>
      <p>{s.youtube_music_sign_in_note}</p>
      <p>{s.youtube_music_risk_note}</p>
      <p>{s.youtube_music_no_sign_in_note}</p>
    </>
  );
}

/** The library panel's card for YouTube Music with no sign-in. */
export function SignInCard({ s = EN, account, send }: AccountProps) {
  return (
    <div className="library-login">
      <SignInNotes s={s} account={account} />
      {account.signing_in ? (
        <button
          type="button"
          className="quiet"
          onClick={() => send({ YouTubeMusic: "CancelSignIn" })}
        >
          {s.cancel}
        </button>
      ) : (
        <button type="button" onClick={() => send({ YouTubeMusic: "SignIn" })}>
          {s.sign_in}
        </button>
      )}
    </div>
  );
}

/** The account's row in Settings: who is signed in, the channel menu and the way out. */
export function AccountRow({ s = EN, account, send }: AccountProps) {
  const service = sourceLabel("YouTubeMusic", s);
  if (!account.signed_in)
    return (
      <div className="setting-row account-row">
        <div className="setting-text">
          <span className="setting-name">{service}</span>
          <div className="setting-about">
            <SignInNotes s={s} account={account} />
          </div>
        </div>
        <button
          type="button"
          className={account.signing_in ? "update-button" : "update-button go"}
          onClick={() =>
            send({
              YouTubeMusic: account.signing_in ? "CancelSignIn" : "SignIn",
            })
          }
        >
          {account.signing_in ? s.cancel : s.sign_in}
        </button>
      </div>
    );
  const channel = selectedChannel(account);
  return (
    <div className="setting-row account-row">
      <Cover src={channel?.image_url} size={40} round fallback="user" />
      <div className="setting-text">
        <span className="setting-name">{channel?.name ?? service}</span>
        {channel && (
          <span className="setting-about">
            {channel.handle ? `${service} · ${channel.handle}` : service}
          </span>
        )}
      </div>
      <div className="setting-controls">
        {account.channels.length > 1 && (
          <select
            className="setting-select"
            aria-label={s.channel}
            value={channel?.id ?? ""}
            onChange={(event) =>
              send({
                YouTubeMusic: {
                  UseChannel: { id: event.currentTarget.value || null },
                },
              })
            }
          >
            {account.channels.map(({ id, name, handle }) => (
              <option key={id ?? ""} value={id ?? ""}>
                {handle ? `${name} (${handle})` : name}
              </option>
            ))}
          </select>
        )}
        <button
          type="button"
          className="update-button"
          onClick={() => send({ YouTubeMusic: "SignOut" })}
        >
          {s.sign_out}
        </button>
      </div>
    </div>
  );
}
