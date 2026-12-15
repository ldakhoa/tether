import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

void main() {
  WidgetsFlutterBinding.ensureInitialized();
  WidgetsBinding.instance.ensureSemantics();
  runApp(const MaterialApp(home: FieldTest()));
}

class FieldTest extends StatefulWidget {
  const FieldTest({super.key});

  @override
  State<FieldTest> createState() => FieldState();
}

class FieldState extends State<FieldTest> {
  final accepted = <String>{};

  Widget field(String name, {bool secure = false, bool digits = false}) {
    return Semantics(
      identifier: name,
      child: TextField(
        obscureText: secure,
        autocorrect: false,
        enableSuggestions: false,
        inputFormatters: digits ? [FilteringTextInputFormatter.digitsOnly] : [],
        decoration: InputDecoration(labelText: name),
        onChanged: (text) {
          if (name == 'moveField') FocusScope.of(context).previousFocus();
          setState(() {
            if (text == (digits ? '42' : 'Đặng 東京🙂')) {
              accepted.add(name);
            } else {
              accepted.remove(name);
            }
          });
        },
      ),
    );
  }

  @override
  Widget build(BuildContext context) {
    return Scaffold(
      body: SafeArea(
        child: Column(children: [
          field('plainField'),
          field('secureField', secure: true),
          field('digitsField', digits: true),
          field('moveField'),
          for (final name in accepted) Text('${name}Accepted'),
        ]),
      ),
    );
  }
}
