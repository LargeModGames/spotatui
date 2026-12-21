import * as WebBrowser from 'expo-web-browser';
import { useState } from 'react';
import { Pressable, ScrollView, StyleSheet, Text, TextInput, View } from 'react-native';

import type { OnboardingQuestion } from '@gui/bindings/OnboardingQuestion';
import type { OnboardingReply } from '@gui/bindings/OnboardingReply';
import type { OnboardingView } from '@gui/bindings/OnboardingView';
import type { Source } from '@gui/bindings/Source';

import { Icon } from '@/components/Icon';
import { colors, fonts, TOUCH, type } from '@/theme';

/** The core's first-launch questions; a link in the transcript (the Spotify login) opens on tap. */
export function Onboarding({ view, onReply }: { view: OnboardingView; onReply: (reply: OnboardingReply) => void }) {
  return (
    <ScrollView contentContainerStyle={styles.page}>
      <Text style={type.title}>
        spota<Text style={{ color: colors.accent }}>tui</Text>
      </Text>
      <Transcript text={view.transcript} />
      {view.pending && <Question key={view.pending.seq} question={view.pending} onReply={onReply} />}
    </ScrollView>
  );
}

function Transcript({ text }: { text: string }) {
  const parts = text.split(/(https?:\/\/\S+)/);
  return (
    <Text style={styles.transcript}>
      {parts.map((part, index) =>
        index % 2 === 1 ? (
          <Text key={index} style={styles.link} onPress={() => WebBrowser.openBrowserAsync(part)}>
            {part}
          </Text>
        ) : (
          part
        ),
      )}
    </Text>
  );
}

function Question({
  question: { seq, ask },
  onReply,
}: {
  question: OnboardingQuestion;
  onReply: (reply: OnboardingReply) => void;
}) {
  const [text, setText] = useState('');
  const [picked, setPicked] = useState<Source[]>([]);
  switch (ask.kind) {
    case 'Line':
      return (
        <View style={styles.question}>
          <Text style={type.body}>{ask.prompt}</Text>
          <TextInput
            value={text}
            onChangeText={setText}
            secureTextEntry={ask.masked}
            style={styles.input}
            placeholderTextColor={colors.dim}
          />
          <Button label="Continue" onPress={() => onReply({ seq, answer: { kind: 'Line', text } })} />
        </View>
      );
    case 'Confirm':
      return (
        <View style={styles.question}>
          <Text style={type.heading}>{ask.title}</Text>
          <Text style={type.small}>{ask.body}</Text>
          <Text style={type.body}>{ask.question}</Text>
          <Button label="Yes" onPress={() => onReply({ seq, answer: { kind: 'Confirm', yes: true } })} />
          <Button label="No" quiet onPress={() => onReply({ seq, answer: { kind: 'Confirm', yes: false } })} />
        </View>
      );
    case 'PickSources': {
      // The core opens the first source of the answer, so the answer keeps the order of the list.
      const sources = ask.options.map((option) => option.source).filter((source) => picked.includes(source));
      return (
        <View style={styles.question}>
          <Text style={type.heading}>Choose your music sources</Text>
          <Text style={type.small}>Pick one or more. You can change the source later in Settings.</Text>
          {ask.options.map(({ source, label, note }) => {
            const checked = picked.includes(source);
            return (
              <Pressable
                key={source}
                style={[styles.source, checked && styles.checked]}
                onPress={() => setPicked(checked ? picked.filter((other) => other !== source) : [...picked, source])}
                accessibilityRole="checkbox"
                accessibilityState={{ checked }}
                accessibilityLabel={label}>
                <View style={styles.words}>
                  <Text style={type.bodyBold}>{label}</Text>
                  <Text style={type.small}>{note}</Text>
                </View>
                {checked && <Icon name="saved" size={22} color={colors.accent} />}
              </Pressable>
            );
          })}
          <Button
            label="Continue"
            disabled={sources.length === 0}
            onPress={() => onReply({ seq, answer: { kind: 'Sources', picked: sources } })}
          />
        </View>
      );
    }
  }
}

function Button({ label, quiet, disabled, onPress }: { label: string; quiet?: boolean; disabled?: boolean; onPress: () => void }) {
  return (
    <Pressable
      style={[styles.button, quiet && styles.quiet, disabled && styles.disabled]}
      onPress={onPress}
      disabled={disabled}
      accessibilityRole="button"
      accessibilityState={{ disabled: !!disabled }}>
      <Text style={[styles.buttonText, quiet && styles.quietText]}>{label}</Text>
    </Pressable>
  );
}

const styles = StyleSheet.create({
  page: { gap: 20, padding: 24, paddingTop: 48 },
  transcript: { fontFamily: fonts.mono, fontSize: 12, lineHeight: 18, color: colors.muted },
  link: { color: colors.accent, textDecorationLine: 'underline' },
  question: { gap: 12 },
  input: {
    borderWidth: 1,
    borderColor: colors.border,
    borderRadius: 4,
    padding: 10,
    color: colors.text,
    fontFamily: fonts.regular,
  },
  button: { height: 48, borderRadius: 24, alignItems: 'center', justifyContent: 'center', backgroundColor: colors.accent },
  buttonText: { fontFamily: fonts.bold, fontSize: 15, color: colors.onAccent },
  quiet: { backgroundColor: 'transparent', borderWidth: 1, borderColor: colors.border },
  quietText: { color: colors.text },
  disabled: { opacity: 0.4 },
  source: {
    minHeight: TOUCH,
    flexDirection: 'row',
    alignItems: 'center',
    gap: 12,
    padding: 14,
    borderRadius: 14,
    borderWidth: 1,
    borderColor: colors.border,
    backgroundColor: colors.surface,
  },
  checked: { borderColor: colors.accent },
  words: { flex: 1, gap: 2 },
});
