import { useFocusEffect, useLocalSearchParams } from 'expo-router';
import { Fragment, useCallback } from 'react';
import { Pressable, StyleSheet, Text, View } from 'react-native';

import { playRequest } from '@gui/libraryModel';
import { albumKind, albumPlay, lengthLine, releaseLine, yearOf } from '@gui/pagesModel';

import { isYouTubeMusic, openCollection, type CollectionParams } from '@/collections';
import { Collection } from '@/components/Collection';
import { Icon } from '@/components/Icon';
import { SongRow } from '@/components/TrackRow';
import { useChannel, useSend } from '@/core-context';
import { playsFrom, usePlayback } from '@/playback';
import { Key, T } from '@/terminal/kit';
import { useTerminal } from '@/terminal/term';
import { colors, fonts, iconButton, type } from '@/theme';
import { useTrackMenu } from '@/trackMenu';

/** An album by the id of the core. */
export default function AlbumScreen() {
  const term = useTerminal();
  const { id, name, image } = useLocalSearchParams<CollectionParams>();
  const send = useSend();
  const { item } = usePlayback();
  const payload = useChannel('album');
  const { isLiked, open } = useTrackMenu();
  const album = payload?.album?.id === id ? payload.album : null;
  // The core keeps one album, so a screen under a newer album asks again when it shows.
  useFocusEffect(
    useCallback(() => {
      if (!album) send({ Open: { Album: { id, from_search: false } } });
    }, [album, id, send]),
  );
  const tracks = album?.tracks ?? [];
  const saved = !!payload?.saved && !!album;
  const playsHere = playsFrom(item, tracks) || (!!album?.uri && item?.context_uri === album.uri);
  const play = (index: number) => {
    const action = isYouTubeMusic(id) ? playRequest(tracks, index) : album && albumPlay(album, index);
    if (action) send(action);
  };
  const released = releaseLine(album?.release_date ?? null);
  const toggleSaved = () => send(saved ? { UnsaveAlbum: id } : { SaveAlbum: id });
  const artists = album?.artists.map((artist, index) => (
    <Fragment key={`${index}-${artist.name}`}>
      {index > 0 && ', '}
      <Text onPress={() => openCollection('artist', artist.id, artist.name)}>{artist.name}</Text>
    </Fragment>
  ));
  const saveLabel = saved ? 'Remove from Your Library' : 'Save to Your Library';
  return (
    <Collection
      ranked
      image={album?.image_url ?? (image || null)}
      title={album?.name ?? name ?? 'Loading…'}
      byline={album && (term ? <T color={term.T.active} lines={2}>{artists}</T> : <Text style={styles.artists} numberOfLines={2}>{artists}</Text>)}
      meta={album ? [albumKind(album.album_type), yearOf(album.release_date), lengthLine(tracks)].filter(Boolean).join(' · ') : undefined}
      action={
        album && (term ? (
          <Key label={saved ? 'Saved' : 'Save'} on={saved} onPress={toggleSaved} hint={saveLabel} />
        ) : (
          <Pressable
            style={styles.icon}
            onPress={toggleSaved}
            accessibilityLabel={saveLabel}
            accessibilityState={{ selected: saved }}>
            <Icon name={saved ? 'saved' : 'addCircle'} size={26} color={saved ? colors.accent : colors.text} />
          </Pressable>
        ))
      }
      playing={playsHere && !!item?.is_playing}
      canPlay={tracks.length > 0}
      onPlay={() => (playsHere ? send('TogglePlayback') : play(0))}
      data={tracks}
      keyExtractor={(track, index) => `${index}-${track.uri}`}
      renderItem={({ item: track, index }) => (
        <SongRow
          track={track}
          cover={false}
          rank={index + 1}
          inset={30}
          liked={isLiked(track)}
          onPress={() => play(index)}
          onMore={() => open(track)}
        />
      )}
      footer={
        !album || !released ? null : term ? (
          <T lines={0} color={term.T.dim} style={{ paddingTop: term.row }}>Released {released}</T>
        ) : (
          <View style={styles.footer}>
            <Text style={type.small}>{released}</Text>
          </View>
        )
      }
    />
  );
}

const styles = StyleSheet.create({
  artists: { fontFamily: fonts.semibold, fontSize: 14, color: 'rgba(255,255,255,0.86)' },
  icon: { ...iconButton, marginTop: -8, marginRight: -10 },
  footer: { paddingHorizontal: 30, paddingTop: 16 },
});
