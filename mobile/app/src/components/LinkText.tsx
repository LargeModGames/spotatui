import * as WebBrowser from 'expo-web-browser';
import { Text, type StyleProp, type TextStyle } from 'react-native';

import { colors } from '@/theme';

/** Text of the core. An address in it opens on tap. */
export function LinkText({ text, style }: { text: string; style?: StyleProp<TextStyle> }) {
  const parts = text.split(/(https?:\/\/\S+)/);
  return (
    <Text style={style}>
      {parts.map((part, index) =>
        index % 2 === 1 ? (
          <Text key={index} style={{ color: colors.accent, textDecorationLine: 'underline' }} onPress={() => WebBrowser.openBrowserAsync(part)}>
            {part}
          </Text>
        ) : (
          part
        ),
      )}
    </Text>
  );
}
