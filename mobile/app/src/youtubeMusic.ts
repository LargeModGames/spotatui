import { useState } from 'react';

import { useChannel } from '@/core-context';

import SpotatuiCore from '../modules/spotatui-core/src/SpotatuiCoreModule';

/** `channel` is undefined until the core has loaded the channels, and null for the login itself. */
type Account = { signedIn: boolean; channel?: string | null };

function isOtherAccount(before: Account, now: Account): boolean {
  if (before.signedIn !== now.signedIn) return true;
  return before.channel !== undefined && now.channel !== undefined && before.channel !== now.channel;
}

/** The library that the screens show. A screen with `key` as its React key starts again for another source or account. */
export function useShownLibrary() {
  const source = useChannel('source');
  const youtube = source?.active === 'YouTubeMusic';
  const account = source?.youtube_music;
  const signedIn = !!account?.signed_in;
  const channel = account?.channels.find((each) => each.selected)?.id;
  const [seen, setSeen] = useState({ signedIn, channel, changes: 0 });
  if (seen.signedIn !== signedIn || seen.channel !== channel) {
    setSeen({ signedIn, channel, changes: seen.changes + (isOtherAccount(seen, { signedIn, channel }) ? 1 : 0) });
  }
  return {
    youtube,
    signedOut: youtube && !signedIn,
    key: youtube ? `YouTubeMusic ${seen.changes}` : 'Spotify',
  };
}

/** The native sign-in page. It gives its cookies to the core, and only the result comes back here. */
export function useYouTubeMusicSignIn() {
  const [open, setOpen] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const signIn = () => {
    setOpen(true);
    setError(null);
    SpotatuiCore.signInToYouTubeMusic().then(
      () => setOpen(false),
      (reason: Error) => {
        setOpen(false);
        setError(reason.message);
      },
    );
  };
  return { open, error, signIn };
}
