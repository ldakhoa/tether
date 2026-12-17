import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/material.dart';

// The benchmark fixture in Flutter. It shows the same screens as the native fixtures and reports
// every tap and resulting state to its own event log, which is the ground truth. See
// Tools/AutomationBench/README.md for the contract every fixture shares.

const rowCount = 200;
const names = ['Alpha', 'Bravo', 'Charlie', 'Delta', 'Echo'];

final counts = <String, int>{};
int sequence = 0;

// The log lands in Documents/bench.events like the native fixtures' log, and the runner reads it the
// same way. Dart has no environment on iOS, so the container is found from its temporary folder.
final logFile = () {
  final file = File('${Directory.systemTemp.absolute.parent.path}/Documents/bench.events');
  file.parent.createSync(recursive: true);
  return file;
}();

void post(Map<String, Object?> event) {
  sequence += 1;
  final line = jsonEncode({
    ...event,
    'seq': sequence,
    't': DateTime.now().microsecondsSinceEpoch * 1000,
  });
  logFile.writeAsStringSync('$line\n', mode: FileMode.append, flush: true);
}

int tap(String control) {
  counts[control] = (counts[control] ?? 0) + 1;
  post({'event': 'tap', 'control': control, 'n': counts[control]});
  return counts[control]!;
}

void state(String control, [Map<String, Object?> fields = const {}]) =>
    post({'event': 'state', 'control': control, ...fields});
void screen(String name) => post({'event': 'screen', 'name': name});

void main() {
  runApp(const MaterialApp(debugShowCheckedModeBanner: false, home: Bench()));
  // The launch event means "drawn and ready", so the runner does not poke at a blank first frame.
  WidgetsBinding.instance.addPostFrameCallback((_) => post({'event': 'launch'}));
}

class Bench extends StatefulWidget {
  const Bench({super.key});
  @override
  State<Bench> createState() => _BenchState();
}

class _BenchState extends State<Bench> {
  String route = 'home';
  String status = 'Ready';
  bool flag = false;
  String listStatus = 'No row picked';
  String dupStatus = 'No edit';
  String orderStatus = 'Not picked';
  List<String> order = [...names];
  bool right = false;

  Widget id(String name, Widget child) =>
      Semantics(identifier: name, container: true, child: child);

  // The identifier sits on the button's label: a semantics node merges into the nearest enclosing
  // container, which for a TextButton is the button's own node, so the platform reports one element.
  Widget button(String title, String name, VoidCallback onPressed) => TextButton(
      onPressed: onPressed,
      child: Semantics(identifier: name, child: Text(title, style: const TextStyle(fontSize: 18))));

  Widget text(String value, String name) =>
      id(name, Text(value, style: const TextStyle(fontSize: 18)));

  void go(String next, String control) {
    tap(control);
    setState(() => route = next);
    screen(next);
  }

  void home() {
    setState(() => route = 'home');
    screen('home');
  }

  Widget page(String statusText, String statusId, String closeId, String closeTitle, List<Widget> body,
      {bool expand = false}) {
    final children = <Widget>[
      text(statusText, statusId),
      button(closeTitle, closeId, () {
        tap(closeId);
        home();
      }),
      ...body,
    ];
    return Scaffold(
      body: SafeArea(
        child: Padding(
          padding: const EdgeInsets.all(16),
          child: expand
              ? Column(crossAxisAlignment: CrossAxisAlignment.start, children: children)
              : ListView(children: children),
        ),
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    switch (route) {
      case 'details':
        return page('Details', 'detail_title', 'btn_detail_back', 'Close details', [text('Detail 1', 'detail_value')]);
      case 'list':
        return page('$listStatus', 'list_status', 'btn_list_back', 'Close list', [
          Expanded(
            child: id(
              'list',
              ListView.builder(
                itemCount: rowCount,
                itemBuilder: (context, i) => id(
                  'row_$i',
                  InkWell(
                    onTap: () {
                      tap('row_$i');
                      setState(() => listStatus = 'Picked row $i');
                      state('row_$i', {'status': 'Picked row $i'});
                    },
                    child: Padding(padding: const EdgeInsets.symmetric(vertical: 12), child: Text('Row $i', style: const TextStyle(fontSize: 18))),
                  ),
                ),
              ),
            ),
          ),
        ], expand: true);
      case 'dups':
        return page(dupStatus, 'dup_status', 'btn_dups_back', 'Close duplicates', [
          for (var k = 0; k < 3; k++)
            Row(children: [
              Expanded(child: Text('Item ${'ABC'[k]}', style: const TextStyle(fontSize: 18))),
              button('Edit', 'dup_$k', () {
                tap('dup_$k');
                setState(() => dupStatus = 'Edited $k');
                state('dup_$k', {'status': 'Edited $k'});
              }),
            ]),
        ]);
      case 'reorder':
        return page(orderStatus, 'order_status', 'btn_reorder_back', 'Close reorder', [
          for (final name in order)
            button(name, 'item_$name', () {
              tap('item_$name');
              setState(() => orderStatus = 'Picked $name');
              state('item_$name', {'status': 'Picked $name', 'order': order});
            }),
          button('Reverse order', 'btn_shuffle', () {
            tap('btn_shuffle');
            setState(() => order = order.reversed.toList());
            state('btn_shuffle', {'order': order});
          }),
        ]);
    }
    return Scaffold(
      body: SafeArea(
        child: ListView(padding: const EdgeInsets.all(16), children: [
          text(status, 'status'),
          Row(mainAxisAlignment: MainAxisAlignment.spaceBetween, children: [
            button('Apply now', 'btn_now', () {
              final n = tap('btn_now');
              setState(() => status = 'Now $n');
              state('btn_now', {'status': 'Now $n'});
            }),
            button('Apply later', 'btn_later', () {
              final n = tap('btn_later');
              Timer(const Duration(milliseconds: 450), () {
                setState(() => status = 'Later $n');
                state('btn_later', {'status': 'Later $n'});
              });
            }),
          ]),
          Row(mainAxisAlignment: MainAxisAlignment.spaceBetween, children: [
            const Text('Notifications', style: TextStyle(fontSize: 18)),
            Semantics(
              identifier: 'sw_flag',
              label: 'Notifications',
              container: true,
              child: Switch(
                value: flag,
                onChanged: (on) {
                  tap('sw_flag');
                  final text = on ? 'Flag on' : 'Flag off';
                  setState(() {
                    flag = on;
                    status = text;
                  });
                  state('sw_flag', {'status': text, 'value': on});
                },
              ),
            ),
          ]),
          SizedBox(
            height: 48,
            child: AnimatedAlign(
              duration: const Duration(milliseconds: 300),
              alignment: right ? Alignment.centerRight : Alignment.centerLeft,
              child: button('Slide', 'btn_moving', () {
                final n = tap('btn_moving');
                setState(() {
                  right = !right;
                  status = 'Moved $n';
                });
                state('btn_moving', {'status': 'Moved $n', 'right': right});
              }),
            ),
          ),
          button('Open details', 'nav_details', () => go('details', 'nav_details')),
          button('Open list', 'nav_list', () => go('list', 'nav_list')),
          button('Duplicates', 'nav_dups', () => go('dups', 'nav_dups')),
          button('Reorder', 'nav_reorder', () => go('reorder', 'nav_reorder')),
          button('Open sheet', 'btn_sheet', () {
            tap('btn_sheet');
            screen('sheet');
            showModalBottomSheet<void>(
              context: context,
              isScrollControlled: true,
              builder: (context) => const Sheet(),
            );
          }),
        ]),
      ),
    );
  }
}

class Sheet extends StatefulWidget {
  const Sheet({super.key});
  @override
  State<Sheet> createState() => _SheetState();
}

class _SheetState extends State<Sheet> {
  String note = '';

  @override
  Widget build(BuildContext context) {
    final home = context.findAncestorStateOfType<_BenchState>()!;
    return Padding(
      padding: EdgeInsets.fromLTRB(24, 24, 24, MediaQuery.of(context).viewInsets.bottom + 24),
      child: Column(mainAxisSize: MainAxisSize.min, crossAxisAlignment: CrossAxisAlignment.start, children: [
        const Text('Add a note', style: TextStyle(fontSize: 20)),
        home.id(
          'sheet_field',
          TextField(
            decoration: const InputDecoration(hintText: 'Note'),
            onChanged: (value) {
              setState(() => note = value);
              state('sheet_field', {'text': value});
            },
          ),
        ),
        home.text('Typed: $note', 'sheet_echo'),
        home.button('Done', 'btn_sheet_done', () {
          tap('btn_sheet_done');
          final text = 'Note: $note';
          home.setState(() => home.status = text);
          Navigator.of(context).pop();
          state('btn_sheet_done', {'status': text});
          screen('home');
        }),
      ]),
    );
  }
}
