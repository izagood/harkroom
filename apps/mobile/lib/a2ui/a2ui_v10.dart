/// A2UI 카탈로그 v10 렌더러 조각(R2m) — 입력 4종(CheckBox·TextField·DateTimeInput·Slider)의 값, `{path}` 바인딩,
/// 표시 함수(formatString·formatNumber·formatCurrency·formatDate·pluralize)와 검사 함수(required·regex·length·numeric·
/// email·and·or·not)를 기기 안에서만 푼다.
///
/// - 데이터 모델은 그림(surface)마다 이 화면의 상태다. 세 번째 메시지 `updateDataModel`(path "/")로 처음 값을 받고,
///   서버로는 Button 누름의 `values` 로만 간다(C2 계약).
/// - 검사는 계약 검사기([checkUi])를 지난 트리만 받는다 — 모양이 어긋나면 조용히 비운 값으로 푼다(던지지 않는다).
library;

import 'package:flutter/material.dart';
import 'package:flutter/services.dart';

import '../i18n/i18n.dart';
import '../ui/tokens.dart';
import 'a2ui_check.dart';

/// 그림 하나의 데이터 모델 — JSON 포인터(`/a/b`, `~` 탈출 없음)로 읽고 쓴다.
class A2uiDataModel {
  A2uiDataModel([Map<String, Object?>? root]) : root = _copy(root ?? const {});

  /// 트리의 세 번째 메시지 `updateDataModel.value`(path "/")로 시작한다. 없거나 어긋나면 빈 모델.
  factory A2uiDataModel.fromTree(List<Object?> tree) {
    if (tree.length < 3) return A2uiDataModel();
    final m = tree[2];
    final u = m is Map ? m['updateDataModel'] : null;
    if (u is! Map || u['path'] != '/' || u['value'] is! Map) return A2uiDataModel();
    return A2uiDataModel(Map<String, Object?>.from(u['value'] as Map));
  }

  final Map<String, Object?> root;

  static Map<String, Object?> _copy(Map m) =>
      {for (final e in m.entries) e.key as String: e.value is Map ? _copy(e.value as Map) : e.value};

  static List<String> _parts(String path) => path.split('/').skip(1).toList();

  Object? get(String path) {
    Object? cur = root;
    for (final p in _parts(path)) {
      if (cur is! Map) return null;
      cur = cur[p];
    }
    return cur;
  }

  void set(String path, Object? value) {
    final parts = _parts(path);
    if (parts.isEmpty) return;
    var cur = root;
    for (final p in parts.take(parts.length - 1)) {
      final next = cur[p];
      if (next is Map<String, Object?>) {
        cur = next;
      } else {
        final made = <String, Object?>{};
        cur[p] = made;
        cur = made;
      }
    }
    cur[parts.last] = value;
  }
}

/// regex 결과 메모 — 그릴 때마다 같은 (패턴, 값)을 다시 돌리지 않는다. 값이 바뀐 칸만 새로 평가된다.
final _regexMemo = <String, bool>{};
const _regexMemoMax = 256;

/// 안전한 부분집합을 지난 패턴을 값에 맞춰 본다(메모). 예외면 false.
bool a2uiRegexTest(String pattern, String value) {
  final key = '$pattern\u0000$value';
  final hit = _regexMemo[key];
  if (hit != null) return hit;
  bool r;
  try {
    r = RegExp(pattern, unicode: true).hasMatch(value);
  } catch (_) {
    r = false;
  }
  if (_regexMemo.length >= _regexMemoMax) _regexMemo.remove(_regexMemo.keys.first);
  _regexMemo[key] = r;
  return r;
}

/// 메모를 비운다(시험용).
void a2uiRegexMemoClear() => _regexMemo.clear();

/// 메모에 든 항목 수(시험용).
int get a2uiRegexMemoSize => _regexMemo.length;

/// `{path}` 바인딩의 경로. 아니면 null.
String? a2uiBindingPath(Object? v) =>
    v is Map && v.length == 1 && v['path'] is String && a2uiBindingPathOk(v['path'] as String) ? v['path'] as String : null;

/// 값 하나를 푼다 — `{path}` 는 모델에서, `{call,args}` 는 함수로, 나머지는 그대로.
Object? a2uiResolve(Object? v, A2uiDataModel dm, [int depth = 0]) {
  final path = a2uiBindingPath(v);
  if (path != null) return dm.get(path);
  if (v is Map && v['call'] is String) return a2uiCall(v, dm, depth);
  return v;
}

/// 사람에게 보일 글자 하나로 — null 은 빈 글자, 정수 같은 수는 소수점 없이.
String a2uiPlain(Object? v) => switch (v) {
      null => '',
      final num n when n.isFinite && n == n.roundToDouble() && n.abs() < 1e15 => n.toInt().toString(),
      _ => v.toString(),
    };

/// Text `text`(글자 | {path} | 표시 함수)를 평문으로.
String a2uiTextOf(Object? text, A2uiDataModel dm) => a2uiPlain(a2uiResolve(text, dm));

final _slotRe = RegExp(r'\$\{(/[A-Za-z0-9_/-]+)\}');
final _emailRe = RegExp(r'^[^\s@]+@[^\s@]+\.[^\s@]+$');

/// 함수 한 번 부름. 검사 함수는 bool, 표시 함수는 글자. 모르는 이름은 null(검사기가 이미 막는다).
Object? a2uiCall(Map call, A2uiDataModel dm, [int depth = 0]) {
  if (depth > a2uiFunctionMaxDepth) return null;
  final args = call['args'] is Map ? call['args'] as Map : const {};
  Object? arg(String k) => a2uiResolve(args[k], dm, depth + 1);
  num? numArg(String k) {
    final v = arg(k);
    return v is num ? v : (v is String ? num.tryParse(v.trim()) : null);
  }

  bool sub(Object? c) => c is Map && a2uiCall(c, dm, depth + 1) == true;
  switch (call['call']) {
    case 'required':
      final v = arg('value');
      return v != null && v != false && (v is! String || v.trim().isNotEmpty);
    case 'regex':
      final p = args['pattern'];
      // 계약의 안전한 부분집합만 평가한다(옛 서버가 저장한 패턴이 와도). 아니면·예외면 검사 실패.
      if (p is! String || !a2uiRegexPatternSafe(p)) return false;
      return a2uiRegexTest(p, a2uiPlain(arg('value')));
    case 'length':
      final n = a2uiPlain(arg('value')).runes.length;
      final mn = args['min'], mx = args['max'];
      return (mn is! num || n >= mn) && (mx is! num || n <= mx);
    case 'numeric':
      final n = numArg('value');
      if (n == null || !n.isFinite) return false;
      final mn = args['min'], mx = args['max'];
      return (mn is! num || n >= mn) && (mx is! num || n <= mx);
    case 'email':
      return _emailRe.hasMatch(a2uiPlain(arg('value')));
    case 'and':
      final vs = args['values'];
      return vs is List && vs.every(sub);
    case 'or':
      final vs = args['values'];
      return vs is List && vs.any(sub);
    case 'not':
      return !sub(args['value']);
    case 'formatString':
      final s = args['value'];
      if (s is! String) return '';
      return s.replaceAllMapped(_slotRe, (m) => a2uiPlain(dm.get(m[1]!)));
    case 'formatNumber':
      final n = numArg('value');
      if (n == null) return '';
      final d = args['decimals'];
      return _fmtNum(n, d is int ? d : null, args['grouping'] != false);
    case 'formatCurrency':
      final n = numArg('value');
      final cur = args['currency'];
      if (n == null || cur is! String) return '';
      final zero = const {'KRW', 'JPY'}.contains(cur);
      final sym = const {'USD': r'$', 'KRW': '₩', 'EUR': '€', 'JPY': '¥', 'GBP': '£'}[cur];
      final body = _fmtNum(n.abs(), zero ? 0 : 2, true);
      return '${n < 0 ? '-' : ''}${sym ?? '$cur '}$body';
    case 'formatDate':
      final v = arg('value');
      final at = v is String ? DateTime.tryParse(v) : null;
      if (at == null) return a2uiPlain(v);
      String two(int x) => x.toString().padLeft(2, '0');
      final date = '${at.year}-${two(at.month)}-${two(at.day)}';
      final time = '${two(at.hour)}:${two(at.minute)}';
      return switch (args['format']) {
        'time' => time,
        'datetime' => '$date $time',
        _ => date,
      };
    case 'pluralize':
      final n = numArg('value');
      final zero = args['zero'], one = args['one'], other = args['other'];
      final pick = n == 0 && zero is String ? zero : n == 1 && one is String ? one : other;
      return pick is String ? pick : '';
  }
  return null;
}

String _fmtNum(num n, int? decimals, bool grouping) {
  final s = decimals == null ? a2uiPlain(n) : n.toStringAsFixed(decimals);
  if (!grouping) return s;
  final neg = s.startsWith('-');
  final body = neg ? s.substring(1) : s;
  final dot = body.indexOf('.');
  final whole = dot < 0 ? body : body.substring(0, dot);
  final frac = dot < 0 ? '' : body.substring(dot);
  final b = StringBuffer();
  for (var i = 0; i < whole.length; i++) {
    if (i > 0 && (whole.length - i) % 3 == 0) b.write(',');
    b.write(whole[i]);
  }
  return '${neg ? '-' : ''}$b$frac';
}

/// 처음으로 실패한 검사의 문구. 모두 지나면 null.
String? a2uiFailingCheck(Object? checks, A2uiDataModel dm) {
  if (checks is! List) return null;
  for (final c in checks) {
    if (c is! Map) continue;
    final cond = c['condition'];
    if (cond is Map && a2uiCall(cond, dm) != true) return c['message'] is String ? c['message'] as String : '';
  }
  return null;
}

/// 입력이 데이터 모델에 값이 없을 때 쓰는 기본값 — 데스크톱과 같다(CheckBox false, Slider min 또는 0, 나머지 빈 글자).
Object? a2uiInputDefault(Map input) => switch (input['component']) {
      'CheckBox' => false,
      'Slider' => input['min'] is num ? input['min'] : 0,
      _ => '',
    };

/// Button `context` → 누름 `values`. 없으면 null.
/// 값은 모델에서 읽고, 모델에 없으면 그 경로에 묶인 입력([components] 중)의 기본값. 그래도 없거나 객체(Map·List)면 null — 데스크톱과 같다.
Map<String, Object?>? a2uiContextValues(Map button, A2uiDataModel dm, [Iterable<Map> components = const []]) {
  final ctx = button['context'];
  if (ctx is! Map || ctx.isEmpty) return null;
  Object? valueAt(String path) {
    var v = dm.get(path);
    if (v == null) {
      for (final c in components) {
        if (a2uiInputComponents.contains(c['component']) && a2uiBindingPath(c['value']) == path) {
          v = a2uiInputDefault(c);
          break;
        }
      }
    }
    return v is Map || v is List ? null : v;
  }

  return {
    for (final e in ctx.entries)
      if (a2uiBindingPath(e.value) != null) e.key as String: valueAt(a2uiBindingPath(e.value)!),
  };
}

/// 링크 버튼(`action.functionCall.call == openUrl`)의 목적지. 링크 버튼이 아니거나 목적지가 다시 보기에 걸리면 null.
({bool link, A2uiHref? href}) a2uiButtonLink(Map button) {
  final a = button['action'];
  final fc = a is Map ? a['functionCall'] : null;
  if (fc is! Map) return (link: false, href: null);
  final args = fc['args'];
  if (fc['call'] != 'openUrl' || args is! Map) return (link: true, href: null);
  return (link: true, href: parseA2uiHref(args['url']));
}

/// 입력 한 칸. 값은 [dm] 에서 읽고, 바꾸면 [onChanged] 로 부르는 쪽이 다시 그린다.
/// 검사 문구는 사람이 이 칸을 건드린 뒤(바꾸거나 포커스가 떠난 뒤)에만 보인다 — 처음 그림에서는 숨긴다.
class A2uiInput extends StatefulWidget {
  const A2uiInput({super.key, required this.c, required this.dm, required this.onChanged, this.enabled = true});
  final Map c;
  final A2uiDataModel dm;
  final VoidCallback onChanged;
  final bool enabled;

  @override
  State<A2uiInput> createState() => _A2uiInputState();
}

class _A2uiInputState extends State<A2uiInput> {
  bool _touched = false;

  Map get c => widget.c;
  bool get enabled => widget.enabled;

  @override
  void didUpdateWidget(A2uiInput old) {
    super.didUpdateWidget(old);
    // 그림이 바뀌어 모델을 새로 시작하면 「건드림」도 처음으로.
    if (!identical(old.dm, widget.dm)) _touched = false;
  }

  void _touch() {
    if (!_touched && mounted) setState(() => _touched = true);
  }

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final dm = widget.dm;
    final id = c['id'] as String;
    final path = a2uiBindingPath(c['value']);
    final label = c['label'] is String ? c['label'] as String : '';
    void put(Object? v) {
      if (path == null) return;
      dm.set(path, v);
      _touched = true;
      widget.onChanged();
    }

    final value = path == null ? null : dm.get(path);
    final Widget field = switch (c['component']) {
      'CheckBox' => InkWell(
          onTap: enabled ? () => put(value != true) : null,
          child: Row(children: [
            Checkbox(key: Key('card-checkbox-$id'), value: value == true, onChanged: enabled ? (v) => put(v == true) : null),
            Expanded(child: Text(label, style: TextStyle(color: k.fg))),
          ]),
        ),
      'TextField' => Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            if (label.isNotEmpty) Text(label, style: TextStyle(fontSize: 13, color: k.fgMuted)),
            _A2uiTextInput(key: Key('card-input-$id'), c: c, initial: a2uiPlain(value), enabled: enabled, onChanged: put),
          ],
        ),
      'Slider' => _slider(context, id, label, value, put),
      'DateTimeInput' => _dateTime(context, id, label, value, put),
      _ => const SizedBox.shrink(),
    };
    final fail = _touched ? a2uiFailingCheck(c['checks'], dm) : null;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        // 포커스가 이 칸 안에서 떠나면 건드린 것으로 본다(이 Focus 자체는 포커스를 받지 않는다).
        Focus(
          canRequestFocus: false,
          skipTraversal: true,
          onFocusChange: (has) {
            if (!has) _touch();
          },
          child: field,
        ),
        if (fail != null && fail.isNotEmpty)
          Padding(
            padding: const EdgeInsets.only(top: 2),
            child: Text('ⓘ $fail', key: Key('card-check-$id'), style: TextStyle(fontSize: 12, color: k.danger)),
          ),
      ],
    );
  }

  Widget _slider(BuildContext context, String id, String label, Object? value, void Function(Object?) put) {
    final k = context.tokens;
    final mn = (c['min'] as num).toDouble();
    final mx = (c['max'] as num).toDouble();
    final step = c['step'];
    final v = (value is num ? value.toDouble() : mn).clamp(mn, mx);
    // step 이 없으면 끌 때 값이 소수 끝까지 나온다 — 보이는 글자만 소수 둘째 자리까지(값은 그대로).
    final shown = step is num ? v : (v * 100).round() / 100;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text('$label · ${a2uiPlain(shown)}', style: TextStyle(fontSize: 13, color: k.fgMuted)),
        Slider(
          key: Key('card-slider-$id'),
          min: mn,
          max: mx,
          divisions: step is num && step > 0 ? ((mx - mn) / step).round().clamp(1, 10000) : null,
          value: v,
          onChanged: enabled ? (x) => put(step is int && mn == mn.roundToDouble() ? x.round() : x) : null,
          onChangeEnd: enabled ? (_) => _touch() : null,
        ),
      ],
    );
  }

  Widget _dateTime(BuildContext context, String id, String label, Object? value, void Function(Object?) put) {
    final k = context.tokens;
    final date = c['enableDate'] != false;
    final time = c['enableTime'] == true;
    final mn = c['min'] is String ? c['min'] as String : null;
    final mx = c['max'] is String ? c['max'] as String : null;
    String two(int x) => x.toString().padLeft(2, '0');
    DateTime? asDate(String? s) => s == null ? null : DateTime.tryParse(time && !date ? '1970-01-01T$s' : s);
    Future<void> pick() async {
      final cur = value is String ? asDate(value) : null;
      final now = DateTime.now();
      final lo = asDate(mn), hi = asDate(mx);
      DateTime? d;
      if (date) {
        final first = lo ?? DateTime(1900);
        final last = hi ?? DateTime(2100);
        var init = cur ?? now;
        if (init.isBefore(first)) init = first;
        if (init.isAfter(last)) init = last;
        d = await showDatePicker(context: context, initialDate: init, firstDate: first, lastDate: last);
        if (d == null) {
          _touch();
          return;
        }
      }
      TimeOfDay? tod;
      if (time) {
        if (!context.mounted) return;
        tod = await showTimePicker(context: context, initialTime: TimeOfDay.fromDateTime(cur ?? now));
        if (tod == null) {
          _touch();
          return;
        }
      }
      final ds = d == null ? '' : '${d.year.toString().padLeft(4, '0')}-${two(d.month)}-${two(d.day)}';
      final ts = tod == null ? '' : '${two(tod.hour)}:${two(tod.minute)}';
      final out = date && time ? '${ds}T$ts' : date ? ds : ts;
      // 범위 밖(시각 고르기는 min·max 를 모른다)은 받지 않는다 — 같은 형식이라 글자 비교가 곧 순서다.
      // 버린 것을 말없이 넘기지 않는다: 고를 수 있는 범위를 알린다.
      if ((mn != null && out.compareTo(mn) < 0) || (mx != null && out.compareTo(mx) > 0)) {
        _touch();
        if (!context.mounted) return;
        String edge(String? s, String whenTimeOnly) => s == null ? (time && !date ? whenTimeOnly : '…') : s.replaceFirst('T', ' ');
        ScaffoldMessenger.maybeOf(context)?.showSnackBar(SnackBar(
          key: Key('card-datetime-range-$id'),
          content: Text(context.t.a2uiTimeOutOfRange(edge(mn, '00:00'), edge(mx, '23:59'))),
        ));
        return;
      }
      put(out);
    }

    final shown = value is String && value.isNotEmpty ? value.replaceFirst('T', ' ') : '—';
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(label, style: TextStyle(fontSize: 13, color: k.fgMuted)),
        OutlinedButton.icon(
          key: Key('card-datetime-$id'),
          onPressed: enabled ? pick : null,
          icon: Icon(time && !date ? Icons.schedule : Icons.event, size: 18),
          label: Text(shown),
        ),
      ],
    );
  }
}

class _A2uiTextInput extends StatefulWidget {
  const _A2uiTextInput({super.key, required this.c, required this.initial, required this.enabled, required this.onChanged});
  final Map c;
  final String initial;
  final bool enabled;
  final void Function(Object?) onChanged;

  @override
  State<_A2uiTextInput> createState() => _A2uiTextInputState();
}

class _A2uiTextInputState extends State<_A2uiTextInput> {
  late final _c = TextEditingController(text: widget.initial);

  @override
  void dispose() {
    _c.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final c = widget.c;
    final variant = c['variant'];
    final max = c['maxLength'] is int ? c['maxLength'] as int : a2uiTextFieldMaxLengthDefault;
    final long = variant == 'longText';
    return TextField(
      controller: _c,
      enabled: widget.enabled,
      // 가림(password) 변형은 계약에 없다 — 늘 보이는 글자.
      obscureText: false,
      minLines: long ? 2 : 1,
      maxLines: long ? 5 : 1,
      keyboardType: variant == 'number' ? const TextInputType.numberWithOptions(decimal: true, signed: true) : null,
      inputFormatters: [LengthLimitingTextInputFormatter(max)],
      decoration: InputDecoration(
        // 이름표는 다른 입력과 같이 위 13pt 한 줄([A2uiInput]) — 여기는 placeholder 만.
        hintText: c['placeholder'] as String?,
        isDense: true,
      ),
      onChanged: widget.onChanged,
    );
  }
}

/// 값을 보내는 버튼 옆 고정 한 줄 — 입력한 값이 이 채널 사람과 에이전트에게 보인다는 것을 미리 알린다(security c1).
class A2uiValuesHint extends StatelessWidget {
  const A2uiValuesHint({super.key});

  @override
  Widget build(BuildContext context) => Padding(
        padding: const EdgeInsets.only(top: 2),
        child: Text(context.t.a2uiValuesHint, style: TextStyle(fontSize: 12, color: context.tokens.fgMuted)),
      );
}
