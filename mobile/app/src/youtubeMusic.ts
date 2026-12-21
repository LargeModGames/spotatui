import { useState } from 'react';

import type { Source } from '@gui/bindings/Source';

import { useChannel } from '@/core-context';

import SpotatuiCore from '../modules/spotatui-core/src/SpotatuiCoreModule';

export function sourceName(source: Source): string {
  return source === 'YouTubeMusic' ? 'YouTube Music' : source;
}

/** The library that the screens show. A screen with `key` as its React key starts again for another source or account. */
export function useShownLibrary() {
  const source = useChannel('source');
  const youtube = source?.active === 'YouTubeMusic';
  const account = source?.youtube_music;
  const channel = account?.channels.find((each) => each.selected)?.id ?? '';
  return {
    youtube,
    signedOut: youtube && !account?.signed_in,
    key: youtube ? `YouTubeMusic ${account?.signed_in} ${channel}` : 'Spotify',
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
