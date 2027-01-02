import { useState } from 'react';

import { isSignedOut, libraryKey } from '@gui/accountModel';

import { useChannel } from '@/core-context';

import SpotatuiCore from '../modules/spotatui-core/src/SpotatuiCoreModule';

/** The library that the screens show. A screen with `key` as its React key starts again for another source or account. */
export function useShownLibrary() {
  const source = useChannel('source') ?? null;
  return { youtube: source?.active === 'YouTubeMusic', signedOut: isSignedOut(source), key: libraryKey(source) };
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
