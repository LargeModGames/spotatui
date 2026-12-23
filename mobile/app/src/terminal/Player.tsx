import { Image } from 'expo-image';
import { router } from 'expo-router';
import type { ReactNode } from 'react';
import { ScrollView, useWindowDimensions } from 'react-native';
import { useSafeAreaInsets } from 'react-native-safe-area-context';

import { Block, Key, Line, Screen, T, TopRow } from '@/terminal/kit';
import { playbarTitle, Progress, TransportKeys } from '@/terminal/Playbar';
import { INNER, useTerm } from '@/terminal/term';
import type { useNowPlaying } from '@/useNowPlaying';

/** The rows of the player that are not the cover. */
const PLAYER_ROWS = 19;

/** The player: the Now Playing panel of the TUI with the cover, then the playbar with all its buttons. */
export function TermPlayer({ model, children }: { model: ReturnType<typeof useNowPlaying>; children: ReactNode }) {
  const { playback, item, openAlbum, openArtist, like } = model;
  const { cw, row, T: colors } = useTerm();
  const { height } = useWindowDimensions();
  const insets = useSafeAreaInsets();
  // The cover is a whole number of rows high and of columns wide, as near to a square as the cells permit.
  const free = Math.floor((height - insets.top - insets.bottom) / row) - PLAYER_ROWS - (item?.context_name ? 1 : 0);
  const coverRows = Math.max(4, Math.min(free, Math.floor((INNER * cw) / row)));
  const coverCols = Math.round((coverRows * row) / cw);
  return (
    <Screen bottom>
      <TopRow
        close="now playing"
        right={item && (
          <>
            <Key label="Devices" onPress={() => router.push('/devices')} hint="Connect to a device" />
            <Key label="Lyrics" onPress={() => router.push('/lyrics')} />
            <Key label="Queue" onPress={() => router.push('/queue')} />
          </>
        )}
      />
      {item ? (
        <ScrollView bounces={false} showsVerticalScrollIndicator={false}>
          <Block round title="Now Playing" titleColor={colors.header}>
            <Image
              source={{ uri: item.image_url ?? undefined }}
              style={{ width: coverCols * cw, height: coverRows * row, alignSelf: 'center' }}
              cachePolicy="memory-disk"
              contentFit="cover"
              accessibilityLabel={`Cover of ${item.album}`}
            />
            <Line>
              <T grow bold onPress={openAlbum}>
                {item.title}
              </T>
            </Line>
            <Line>
              <T grow color={colors.active} onPress={openArtist}>
                {item.artists.join(', ')}
              </T>
            </Line>
            <Line gap={0}>
              <T w={8} color={colors.dim}>
                Device
              </T>
              <T grow>{playback?.device ?? 'No device'}</T>
            </Line>
            {!!item.context_name && (
              <Line gap={0}><T w={8} color={colors.dim}>From</T><T grow>{item.context_name}</T></Line>
            )}
            {children}
          </Block>
          <Block round title={playbarTitle(item)}>
            <TransportKeys full>
              {like && <Key label="Like" on={like.liked} onPress={like.onPress} hint={like.label} />}
            </TransportKeys>
            <Progress item={item} tall />
          </Block>
        </ScrollView>
      ) : (
        <Block round title="Now Playing">
          <T>Nothing is playing</T>
        </Block>
      )}
    </Screen>
  );
}
