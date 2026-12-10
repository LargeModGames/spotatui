import { router, useFocusEffect, useLocalSearchParams } from 'expo-router';
import { Fragment, useCallback } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';

import { albumKind, albumPlay, lengthLine, releaseLine, yearOf } from '@gui/pagesModel';

import { Collection } from '@/components/Collection';
import { Icon } from '@/components/Icon';
import { TrackRow } from '@/components/TrackRow';
import { useChannel, useSend } from '@/core-context';
import { clock, usePlayback } from '@/playback';
import { colors, fonts, TOUCH, type } from '@/theme';
import { openTrackMenu } from '@/trackMenu';

/** An album by its Spotify id; `name` and `image` show while it loads. */
export default function AlbumScreen() {
  const { id, name, image } = useLocalSearchParams<{ id: string; name?: string; image?: string }>();
  const send = useSend();
  const { item } = usePlayback();
  const payload = useChannel('album');
  const library = useChannel('library');
  const likedSongs = useChannel('liked');
  const album = payload?.album?.id === id ? payload.album : null;
  // The core keeps one album, so a screen under a newer album asks again when it shows.
  useFocusEffect(
    useCallback(() => {
      if (!album) send({ Open: { Album: { id, from_search: false } } });
    }, [album, id, send]),
  );
  const tracks = album?.tracks ?? [];
  const saved = !!payload?.saved && !!album;
  const playsHere = !!album?.uri && item?.context_uri === album.uri;
  const year = yearOf(album?.release_date ?? null);
  const released = releaseLine(album?.release_date ?? null);
  const editable = (library?.spotify ?? []).filter((playlist) => library?.editable.includes(playlist.uri));
  const play = (index: number) => {
    const action = album && albumPlay(album, index);
    if (action) send(action);
  };
  return (
    <Collection
      image={album?.image_url ?? (image || null)}
      title={album?.name ?? name ?? 'Loading…'}
      byline={
        album && (
          <Text style={styles.artists} numberOfLines={2}>
            {album.artists.map((artist, index) => (
              <Fragment key={`${index}-${artist.name}`}>
                {index > 0 && ', '}
                <Text
                  onPress={() =>
                    artist.id && router.push({ pathname: '/artist/[id]', params: { id: artist.id, name: artist.name } })
                  }>
                  {artist.name}
                </Text>
              </Fragment>
            ))}
          </Text>
        )
      }
      meta={album ? [albumKind(album.album_type), year, lengthLine(tracks)].filter(Boolean).join(' · ').toUpperCase() : undefined}
      action={
        album && (
          <Pressable
            style={styles.icon}
            onPress={() => send(saved ? { UnsaveAlbum: id } : { SaveAlbum: id })}
            accessibilityLabel={saved ? 'Remove from Your Library' : 'Save to Your Library'}
            accessibilityState={{ selected: saved }}>
            <Icon name={saved ? 'saved' : 'addCircle'} size={26} color={saved ? colors.accent : colors.text} />
          </Pressable>
        )
      }
      playing={playsHere && !!item?.is_playing}
      canPlay={tracks.length > 0}
      onPlay={() => (playsHere ? send('TogglePlayback') : play(0))}
      shuffle={!!item?.shuffle}
      onShuffle={() => send({ SetShuffle: !item?.shuffle })}
      data={tracks}
      keyExtractor={(track, index) => `${index}-${track.uri}`}
      renderItem={({ item: track, index }) => (
        <TrackRow
          image={null}
          cover={false}
          rank={index + 1}
          inset={30}
          title={track.name}
          subtitle={track.artists.join(', ')}
          duration={clock(track.duration_ms)}
          playing={!!track.uri && track.uri === item?.uri}
          onPress={() => play(index)}
          onQueue={() => send({ QueueTrack: track })}
          onMore={() =>
            openTrackMenu(track, !!likedSongs?.tracks.some((liked) => liked.uri === track.uri), editable, send)
          }
        />
      )}
      footer={
        album && released ? (
          <View style={styles.footer}>
            <Text style={type.small}>{released}</Text>
          </View>
        ) : null
      }
    />
  );
}

const styles = StyleSheet.create({
  artists: { fontFamily: fonts.semibold, fontSize: 14, color: 'rgba(255,255,255,0.86)' },
  icon: { width: TOUCH, height: TOUCH, marginTop: -8, marginRight: -10, alignItems: 'center', justifyContent: 'center' },
  footer: { paddingHorizontal: 30, paddingTop: 16 },
});
