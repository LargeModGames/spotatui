import { Share } from 'react-native';

import type { Action } from '@gui/bindings/Action';
import type { PlaylistInfo } from '@gui/bindings/PlaylistInfo';
import type { TrackInfo } from '@gui/bindings/TrackInfo';
import { trackMenu, type MenuEntry, type RowContext } from '@gui/trackMenuModel';

import { openCollection } from '@/collections';
import type { IconName } from '@/components/Icon';
import { useChannel, useSend } from '@/core-context';
import { openMenu, type MenuRow } from '@/menu';

const ICONS: Record<string, IconName> = {
  'add-playlist': 'add',
  remove: 'remove',
  save: 'heart',
  queue: 'queueAdd',
  artists: 'artist',
  album: 'album',
};

/** Album and playlist menus use the same liked state and editable destinations. */
export function useTrackMenu(likedSongs = false) {
  const send = useSend();
  const library = useChannel('library');
  const marks = useChannel('liked_marks');
  const editable = (library?.spotify ?? []).filter((playlist) => library?.editable.includes(playlist.uri));
  const isLiked = (track: TrackInfo) => likedSongs || (!!track.id && !!marks?.includes(track.id));
  const open = (track: TrackInfo, context?: RowContext) => openTrackMenu(track, isLiked(track), editable, send, context);
  return { library, isLiked, open };
}

/** Opens the menu of a track row: the same entries as the desktop app, without the pages the phone does not have. */
function openTrackMenu(
  track: TrackInfo,
  liked: boolean,
  playlists: PlaylistInfo[],
  send: (action: Action) => void,
  context: RowContext = {},
) {
  const row = (entry: MenuEntry): MenuRow[] => {
    const base = { id: entry.id, label: entry.label, icon: ICONS[entry.id] };
    switch (entry.kind) {
      case 'action':
        return [{ ...base, onPress: () => send(entry.action) }];
      case 'copy':
        return [{ ...base, onPress: () => void Share.share({ message: entry.text }) }];
      case 'submenu':
        return [{ ...base, entries: entry.entries.flatMap(row) }];
      case 'open':
        if (entry.view.page === 'album') {
          const id = entry.view.id;
          return [{ ...base, onPress: () => openCollection('album', id) }];
        }
        if (entry.view.page === 'artist') {
          const { id, name } = entry.view;
          return [{ ...base, icon: 'artist', onPress: () => openCollection('artist', id, name) }];
        }
        return [];
    }
  };
  openMenu({
    title: track.name,
    subtitle: track.artists.join(', '),
    image: track.image_url,
    groups: trackMenu(track, liked, playlists, context)
      .map((group) => group.flatMap(row))
      .filter((group) => group.length > 0),
  });
}
