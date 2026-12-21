import { FlatList } from 'react-native';

import type { CollectionProps } from '@/components/Collection';
import { useShuffle } from '@/playback';
import { Block, Fit, Key, Line, Screen, Spacer, T, TopRow } from '@/terminal/kit';
import { Footer } from '@/terminal/Playbar';
import { useTerm } from '@/terminal/term';

/** A track table with a fixed header and two rows per song. */
export function TermCollection<Row>({
  title, meta, byline, playing, canPlay, onPlay, action, tools, ranked, data, renderItem, keyExtractor, onEndReached, footer,
}: CollectionProps<Row>) {
  const { shuffle, toggleShuffle } = useShuffle();
  const { row, T: colors } = useTerm();
  return (
    <Screen>
      <TopRow />
      <Block grow title={title} titleColor={colors.header} right={ranked ? undefined : meta}>
        <Line h={2}>
          <Key label={playing ? 'Pause' : 'Play'} onPress={onPlay} disabled={!canPlay} hint={playing ? `Pause ${title}` : `Play ${title}`} />
          <Key label="Shuffle" on={shuffle} onPress={toggleShuffle} />
          <Spacer />
          {action}
        </Line>
        {tools}
        {byline}
        {ranked && !!meta && <T color={colors.dim}>{meta}</T>}
        <Line gap={0}>
          <T w={ranked ? 3 : 2} color={colors.header}>
            {ranked ? '#' : ''}
          </T>
          <T grow color={colors.header}>
            Title
          </T>
          <T w={6} align="right" color={colors.header}>
            Length
          </T>
          <T w={6} align="right" color={colors.header}>More</T>
        </Line>
        <Fit rows={2}>
          <FlatList
            data={data}
            renderItem={renderItem}
            keyExtractor={keyExtractor}
            onEndReached={onEndReached}
            getItemLayout={(_, index) => ({ length: row * 2, offset: row * 2 * index, index })}
            snapToInterval={row * 2}
            initialNumToRender={12}
            windowSize={9}
            keyboardShouldPersistTaps="handled"
            ListFooterComponent={footer}
          />
        </Fit>
      </Block>
      <Footer />
    </Screen>
  );
}
