import React, {useRef, useState} from 'react';
import {Text, TextInput, View} from 'react-native';

const names = ['plainField', 'secureField', 'digitsField', 'moveField'];

export default function App() {
  const [values, setValues] = useState<Record<string, string>>({});
  const plain = useRef<TextInput>(null);
  return (
    <View style={{paddingTop: 72, paddingHorizontal: 16}}>
      {names.map(name => (
        <TextInput
          key={name}
          ref={name === 'plainField' ? plain : undefined}
          testID={name}
          accessibilityLabel={name}
          style={{height: 52, borderWidth: 1}}
          autoCorrect={false}
          autoCapitalize="none"
          secureTextEntry={name === 'secureField'}
          value={values[name] ?? ''}
          onChangeText={text => {
            const value = name === 'digitsField' ? text.replace(/[^0-9]/g, '') : text;
            setValues(previous => ({...previous, [name]: value}));
            if (name === 'moveField') plain.current?.focus();
          }}
        />
      ))}
      {names.map(name =>
        values[name] === (name === 'digitsField' ? '42' : 'Đặng 東京🙂')
          ? <Text key={name}>{name}Accepted</Text>
          : null,
      )}
    </View>
  );
}
