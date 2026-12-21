import { Pressable, StyleSheet, Text, View } from 'react-native';

import type { YouTubeMusicChannel } from '@gui/bindings/YouTubeMusicChannel';

import { Cover } from '@/components/Cover';
import { Icon } from '@/components/Icon';
import { useChannel, useSend } from '@/core-context';
import { Block, Choice, Key, Line, T } from '@/terminal/kit';
import { useTerminal } from '@/terminal/term';
import { colors, fonts, TOUCH, type } from '@/theme';
import { useYouTubeMusicSignIn } from '@/youtubeMusic';

const INVITE = 'Sign in with Google to see your playlists, liked songs, albums and artists. Search and playback work with no sign-in.';
const NOTICE = 'YouTube Music has no official interface for apps like spotatui. Google can restrict an account that uses one.';

/** The YouTube Music account: the sign-in with its notice, or the channels and the sign-out. */
export function YouTubeMusicCard() {
  const term = useTerminal();
  const send = useSend();
  const account = useChannel('source')?.youtube_music;
  const { open, error, signIn } = useYouTubeMusicSignIn();
  if (!account) return null;
  const signOut = () => send({ YouTubeMusic: 'SignOut' });
  const label = open ? 'Signing in…' : 'Sign in with Google';
  if (term) {
    return (
      <Block title="YouTube Music">
        {account.signed_in ? (
          account.channels.map((channel) => (
            <Choice key={channel.id} label={channel.name} meta={channel.handle ?? ''} on={channel.selected} onPress={() => select(channel, send)} />
          ))
        ) : (
          <>
            <T lines={0}>{INVITE}</T>
            <T lines={0} color={term.T.dim}>{NOTICE}</T>
            {error && <T lines={0} color={term.T.active}>{error}</T>}
          </>
        )}
        <Line h={2}>
          {account.signed_in ? <Key label="Sign out" onPress={signOut} /> : <Key label={label} onPress={signIn} disabled={open} />}
        </Line>
      </Block>
    );
  }
  return (
    <View style={styles.card}>
      <Text style={type.heading}>YouTube Music</Text>
      {account.signed_in ? (
        account.channels.map((channel) => <ChannelRow key={channel.id} channel={channel} onPress={() => select(channel, send)} />)
      ) : (
        <>
          <Text style={type.body}>{INVITE}</Text>
          <Text style={type.small}>{NOTICE}</Text>
          {error && <Text style={[type.small, { color: colors.accent }]}>{error}</Text>}
        </>
      )}
      <Pressable
        style={[styles.button, account.signed_in ? styles.quiet : styles.main, open && styles.waiting]}
        onPress={account.signed_in ? signOut : signIn}
        disabled={open}
        accessibilityRole="button">
        <Text style={[styles.buttonText, { color: account.signed_in ? colors.text : colors.onAccent }]}>
          {account.signed_in ? 'Sign out' : label}
        </Text>
      </Pressable>
    </View>
  );
}

function select(channel: YouTubeMusicChannel, send: ReturnType<typeof useSend>) {
  if (!channel.selected) send({ YouTubeMusic: { UseChannel: { id: channel.id } } });
}

function ChannelRow({ channel, onPress }: { channel: YouTubeMusicChannel; onPress: () => void }) {
  return (
    <Pressable
      style={styles.channel}
      onPress={onPress}
      accessibilityRole="radio"
      accessibilityState={{ checked: channel.selected }}
      accessibilityLabel={channel.name}>
      <Cover uri={channel.image_url} size={36} radius={18} fallback="artist" />
      <View style={styles.words}>
        <Text style={type.bodyBold} numberOfLines={1}>{channel.name}</Text>
        {channel.handle && <Text style={type.small} numberOfLines={1}>{channel.handle}</Text>}
      </View>
      {channel.selected && <Icon name="saved" size={20} color={colors.accent} />}
    </Pressable>
  );
}

const styles = StyleSheet.create({
  card: {
    gap: 12,
    padding: 18,
    borderRadius: 20,
    backgroundColor: colors.tile,
    borderWidth: 1,
    borderColor: colors.tileBorder,
  },
  channel: { minHeight: TOUCH, flexDirection: 'row', alignItems: 'center', gap: 12 },
  words: { flex: 1, minWidth: 0 },
  button: { height: TOUCH, borderRadius: TOUCH / 2, alignItems: 'center', justifyContent: 'center' },
  main: { backgroundColor: colors.accent },
  quiet: { borderWidth: 1, borderColor: colors.border },
  waiting: { opacity: 0.5 },
  buttonText: { fontFamily: fonts.bold, fontSize: 14 },
});
