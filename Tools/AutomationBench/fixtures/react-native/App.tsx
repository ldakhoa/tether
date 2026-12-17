import React, {useEffect, useRef, useState} from 'react';
import {
  Animated,
  FlatList,
  Modal,
  Pressable,
  ScrollView,
  StyleSheet,
  Switch,
  Text,
  TextInput,
  View,
} from 'react-native';

// The benchmark fixture in React Native. It shows the same screens as the native fixtures and reports
// every tap and resulting state to the runner's event collector, which is the ground truth. See
// Tools/AutomationBench/README.md for the contract every fixture shares.

const LOG_URL = 'http://127.0.0.1:47615/log';
const ROWS = 200;
const NAMES = ['Alpha', 'Bravo', 'Charlie', 'Delta', 'Echo'];

const counts: {[control: string]: number} = {};
let queue: Promise<unknown> = Promise.resolve();

// Events go out one at a time so the collector sees them in the order they happened.
function post(event: {[key: string]: unknown}) {
  queue = queue.then(() =>
    fetch(LOG_URL, {
      method: 'POST',
      headers: {'Content-Type': 'application/json'},
      body: JSON.stringify(event),
    }).catch(() => undefined),
  );
}
const tap = (control: string) => {
  counts[control] = (counts[control] || 0) + 1;
  post({event: 'tap', control, n: counts[control]});
  return counts[control];
};
const state = (control: string, fields: {[key: string]: unknown} = {}) =>
  post({event: 'state', control, ...fields});
const screen = (name: string) => post({event: 'screen', name});

type Route = 'home' | 'details' | 'list' | 'dups' | 'reorder';

// A line of text with an identifier. The identifier goes on an accessible view around the text, as it
// does on a button; on iOS a testID on a bare Text is not exposed.
function Label({id, value, style}: {id: string; value: string; style?: object}) {
  return (
    <View testID={id} accessible accessibilityLabel={value}>
      <Text style={style || styles.text}>{value}</Text>
    </View>
  );
}

function Button({title, id, onPress}: {title: string; id: string; onPress: () => void}) {
  return (
    <Pressable testID={id} accessibilityRole="button" onPress={onPress} style={styles.button}>
      <Text style={styles.buttonText}>{title}</Text>
    </Pressable>
  );
}

function Screen({
  status,
  statusId,
  closeId,
  closeTitle,
  onClose,
  children,
}: {
  status: string;
  statusId: string;
  closeId: string;
  closeTitle: string;
  onClose: () => void;
  children?: React.ReactNode;
}) {
  return (
    <View style={styles.screen}>
      <Label id={statusId} value={status} />
      <Button
        title={closeTitle}
        id={closeId}
        onPress={() => {
          tap(closeId);
          onClose();
        }}
      />
      {children}
    </View>
  );
}

export default function App() {
  const [route, setRoute] = useState<Route>('home');
  const [status, setStatus] = useState('Ready');
  const [flag, setFlag] = useState(false);
  const [sheet, setSheet] = useState(false);
  const [note, setNote] = useState('');
  const [listStatus, setListStatus] = useState('No row picked');
  const [dupStatus, setDupStatus] = useState('No edit');
  const [orderStatus, setOrderStatus] = useState('Not picked');
  const [order, setOrder] = useState(NAMES);
  const slide = useRef(new Animated.Value(0)).current;
  const right = useRef(false);
  const lane = useRef(0);

  useEffect(() => post({event: 'launch'}), []);

  const go = (next: Route, control: string) => {
    tap(control);
    setRoute(next);
    screen(next);
  };
  const home = () => {
    setRoute('home');
    screen('home');
  };

  if (route === 'details') {
    return (
      <Screen status="Details" statusId="detail_title" closeId="btn_detail_back" closeTitle="Close details" onClose={home}>
        <Label id="detail_value" value="Detail 1" />
      </Screen>
    );
  }
  if (route === 'list') {
    return (
      <Screen status={listStatus} statusId="list_status" closeId="btn_list_back" closeTitle="Close list" onClose={home}>
        <FlatList
          testID="list"
          data={Array.from({length: ROWS}, (_, i) => i)}
          keyExtractor={i => String(i)}
          renderItem={({item}) => (
            <Pressable
              testID={`row_${item}`}
              accessibilityRole="button"
              style={styles.row}
              onPress={() => {
                tap(`row_${item}`);
                setListStatus(`Picked row ${item}`);
                state(`row_${item}`, {status: `Picked row ${item}`});
              }}>
              <Text style={styles.text}>{`Row ${item}`}</Text>
            </Pressable>
          )}
        />
      </Screen>
    );
  }
  if (route === 'dups') {
    return (
      <Screen status={dupStatus} statusId="dup_status" closeId="btn_dups_back" closeTitle="Close duplicates" onClose={home}>
        {['A', 'B', 'C'].map((name, k) => (
          <View key={name} style={styles.line}>
            <Text style={styles.text}>{`Item ${name}`}</Text>
            <Button
              title="Edit"
              id={`dup_${k}`}
              onPress={() => {
                tap(`dup_${k}`);
                setDupStatus(`Edited ${k}`);
                state(`dup_${k}`, {status: `Edited ${k}`});
              }}
            />
          </View>
        ))}
      </Screen>
    );
  }
  if (route === 'reorder') {
    return (
      <Screen status={orderStatus} statusId="order_status" closeId="btn_reorder_back" closeTitle="Close reorder" onClose={home}>
        {order.map(name => (
          <Button
            key={name}
            title={name}
            id={`item_${name}`}
            onPress={() => {
              tap(`item_${name}`);
              setOrderStatus(`Picked ${name}`);
              state(`item_${name}`, {status: `Picked ${name}`, order});
            }}
          />
        ))}
        <Button
          title="Reverse order"
          id="btn_shuffle"
          onPress={() => {
            tap('btn_shuffle');
            const next = [...order].reverse();
            setOrder(next);
            state('btn_shuffle', {order: next});
          }}
        />
      </Screen>
    );
  }

  return (
    <ScrollView testID="home_scroll" contentContainerStyle={styles.content}>
      <Label id="status" value={status} />
      <View style={styles.line}>
        <Button
          title="Apply now"
          id="btn_now"
          onPress={() => {
            const n = tap('btn_now');
            setStatus(`Now ${n}`);
            state('btn_now', {status: `Now ${n}`});
          }}
        />
        <Button
          title="Apply later"
          id="btn_later"
          onPress={() => {
            const n = tap('btn_later');
            setTimeout(() => {
              setStatus(`Later ${n}`);
              state('btn_later', {status: `Later ${n}`});
            }, 450);
          }}
        />
      </View>
      <View style={styles.line}>
        <Text style={styles.text}>Notifications</Text>
        <Switch
          testID="sw_flag"
          accessibilityLabel="Notifications"
          value={flag}
          onValueChange={on => {
            tap('sw_flag');
            setFlag(on);
            const text = on ? 'Flag on' : 'Flag off';
            setStatus(text);
            state('sw_flag', {status: text, value: on});
          }}
        />
      </View>
      <View style={styles.lane} onLayout={e => (lane.current = e.nativeEvent.layout.width)}>
        <Animated.View style={{transform: [{translateX: slide}], alignSelf: 'flex-start'}}>
          <Button
            title="Slide"
            id="btn_moving"
            onPress={() => {
              const n = tap('btn_moving');
              right.current = !right.current;
              Animated.timing(slide, {
                toValue: right.current ? lane.current - 90 : 0,
                duration: 300,
                useNativeDriver: true,
              }).start();
              setStatus(`Moved ${n}`);
              state('btn_moving', {status: `Moved ${n}`, right: right.current});
            }}
          />
        </Animated.View>
      </View>
      <Button title="Open details" id="nav_details" onPress={() => go('details', 'nav_details')} />
      <Button title="Open list" id="nav_list" onPress={() => go('list', 'nav_list')} />
      <Button title="Duplicates" id="nav_dups" onPress={() => go('dups', 'nav_dups')} />
      <Button title="Reorder" id="nav_reorder" onPress={() => go('reorder', 'nav_reorder')} />
      <Button
        title="Open sheet"
        id="btn_sheet"
        onPress={() => {
          tap('btn_sheet');
          setSheet(true);
          screen('sheet');
        }}
      />
      <Modal visible={sheet} animationType="slide" presentationStyle="pageSheet" onRequestClose={() => setSheet(false)}>
        <ScrollView style={styles.sheet} keyboardShouldPersistTaps="handled">
          <Text style={styles.heading}>Add a note</Text>
          <TextInput
            testID="sheet_field"
            placeholder="Note"
            autoCorrect={false}
            autoCapitalize="none"
            spellCheck={false}
            style={styles.input}
            onChangeText={text => {
              setNote(text);
              state('sheet_field', {text});
            }}
          />
          <Label id="sheet_echo" value={`Typed: ${note}`} />
          <Button
            title="Done"
            id="btn_sheet_done"
            onPress={() => {
              tap('btn_sheet_done');
              const text = `Note: ${note}`;
              setStatus(text);
              setSheet(false);
              state('btn_sheet_done', {status: text});
              screen('home');
            }}
          />
        </ScrollView>
      </Modal>
    </ScrollView>
  );
}

const styles = StyleSheet.create({
  content: {padding: 16, paddingTop: 70, gap: 12},
  screen: {flex: 1, padding: 16, paddingTop: 70, gap: 12},
  sheet: {flex: 1, padding: 24, paddingTop: 40, gap: 14},
  line: {flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between', gap: 12},
  lane: {height: 44},
  row: {paddingVertical: 12},
  text: {fontSize: 18, color: '#111'},
  heading: {fontSize: 20, fontWeight: '600', color: '#111'},
  button: {paddingVertical: 8, paddingHorizontal: 12},
  buttonText: {fontSize: 18, color: '#0a63d6'},
  input: {borderWidth: 1, borderColor: '#999', borderRadius: 6, padding: 10, fontSize: 18},
});
