import 'dart:async';

import '../api/thread_plan.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:flutter/services.dart';
import 'package:url_launcher/url_launcher.dart';

import '../ui/states.dart';
import '../ui/tokens.dart';
import '../i18n/i18n.dart';
import 'markdown.dart';

/// 본문 속 `@handle`. 앞에 handle 글자가 오면 부름이 아니다(`a@b.io`). 원본 `HANDLE_PATTERN` 과 같은 폭.
/// 본문 속 맨 uuid(첨부 id 후보). 앞뒤에 id 글자가 붙으면 아니다.
final _bareUuid = RegExp(r'(?<![0-9A-Za-z/-])[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}(?![0-9A-Za-z-])');

final _mention = RegExp(r'(^|[^A-Za-z0-9_@-])@[A-Za-z0-9_-]{2,32}');

/// 본문을 마크다운으로 그린다. 메시지 줄이 쓴다.
///
/// 글자 크기·색은 토큰에서 온다(본문 15/1.5). 코드는 고정폭 + `surfaceSunken` 바탕, 인용은 왼쪽 선.
class MarkdownBody extends StatefulWidget {
  const MarkdownBody(this.source, {super.key, this.openLink, this.openMessage, this.planRefChip, this.messageRefChip, this.attachmentRefChip});

  final String source;

  /// 링크를 여는 길. 시험이 바꿔 끼운다. 기본은 **앱 밖 브라우저**다 — 앱 안 웹뷰로 열면 남이
  /// 건 페이지가 앱의 모양을 빌린다.
  final Future<void> Function(Uri uri)? openLink;

  /// `harkroom://message/<id>` 를 여는 길(앱 안 이동). **없으면 그 링크는 글자로만 남는다** — 눌러도
  /// 아무 일 없는 링크를 그리면 사람은 앱이 멈춘 줄 안다(데스크톱 `MessageBody` 의 같은 규율).
  final Future<void> Function(String messageId)? openMessage;

  /// 계획 단계 칩을 그리는 길. 없으면 글자로만 남는다.
  final Widget Function(PlanRef ref)? planRefChip;

  /// 맨 `harkroom://message/<id>` 링크를 칩으로 그리는 길. `null` 을 돌려주면(또는 길이 없으면) 지금처럼
  /// 밑줄 링크로 남는다 — 옛 서버(미리보기 404)일 때.
  final Widget? Function(String messageId, String text, VoidCallback onTap)? messageRefChip;

  /// 본문 속 맨 uuid(첨부 id 일 수 있다)를 칩으로 그리는 길. 칩 쪽이 첨부가 아니면 글자로 둔다.
  final Widget? Function(String id, String text)? attachmentRefChip;

  @override
  State<MarkdownBody> createState() => _MarkdownBodyState();
}

class _MarkdownBodyState extends State<MarkdownBody> {
  /// 블록 위젯의 키. 같은 종류가 한 본문에 둘 이상 올 수 있으므로(표 둘·형제 목록 둘) **순번을
  /// 붙인다** — 같은 `Key('md-list')` 를 형제가 나눠 가지면 debug 빌드가 `Duplicate keys` 로
  /// 멈춘다(security #1060 N1). 시험은 [mdKind] 로 종류만 본다.
  var _keySeq = 0;
  Key _key(String kind) => ValueKey<(String, int)>((kind, _keySeq++));

  /// 링크마다 하나, 본문 안 순번으로 잡는다. **다시 그릴 때 버리지 않고 이어 쓴다** — 누르는 동안
  /// 눌림 표시를 그리려고 다시 그리는데, 그때 손가락이 잡은 인식기를 버리면 그 탭이 사라진다.
  /// 남는 것과 **화면이 사라질 때** 버린다 — 안 버리면 줄이 스크롤될 때마다 샌다.
  final _recognizers = <TapGestureRecognizer>[];
  var _linkSeq = 0;

  /// 손가락이 올라가 있는 링크(순번). 누르는 순간부터 바탕을 깐다 — 떼기 전에 "잡혔다"가 보인다.
  int? _pressed;

  /// 앱 안 이동이 진행 중인 링크(순번). 메시지 조회·채널 열기를 거쳐 1초 넘게 걸릴 수 있는데, 그 사이
  /// 아무 변화가 없으면 사람은 눌린 줄 모르고 또 누른다(스레드 ae5505cc). 끝날 때까지 바탕을 두고,
  /// 그 사이 다시 누른 것은 버린다 — 같은 스레드가 두 번 쌓인다.
  int? _busy;

  @override
  void dispose() {
    for (final r in _recognizers) {
      r.dispose();
    }
    super.dispose();
  }

  void _setPressed(int? i) {
    if (mounted && _pressed != i) setState(() => _pressed = i);
  }

  Future<void> _open(MdLink link, int i) async {
    // 앱 안 링크는 OS 를 거치지 않는다. 확인 시트도 없다 — 가는 곳이 이 앱의, 내가 볼 수 있는
    // 메시지뿐이고(서버가 403 으로 거른다) 밖으로 나가는 것이 없다.
    final messageId = link.messageId;
    if (messageId != null) {
      if (_busy != null) return;
      setState(() => _busy = i);
      try {
        await widget.openMessage?.call(messageId);
      } finally {
        if (mounted) setState(() => _busy = null);
      }
      return;
    }
    // 열기 직전에 **한 번 더** 거른다 — 파서가 걸렀어도, 이 함수가 받는 것은 늘 http(s) 여야 한다.
    final safe = link.uri == null ? null : safeLinkUri(link.uri.toString());
    if (safe == null) return;
    // 보이는 글자와 실제 주소가 다를 수 있으면 **열기 전에 실제 주소를 보이고 묻는다.**
    if (linkNeedsConfirm(link)) {
      final ok = await showLinkConfirm(context, safe);
      if (ok != true || !mounted) return;
    }
    final open = widget.openLink ?? (u) => launchUrl(u, mode: LaunchMode.externalApplication);
    await open(safe);
  }

  @override
  Widget build(BuildContext context) {
    _keySeq = 0;
    _linkSeq = 0;

    final k = context.tokens;
    final base = TextStyle(fontSize: HarkroomType.body, height: HarkroomType.bodyHeight, color: k.fg);
    final blocks = parseMarkdown(widget.source);
    final children = <Widget>[];
    for (final b in blocks) {
      if (children.isNotEmpty) children.add(const SizedBox(height: 6));
      children.add(_block(context, b, base, k));
    }
    // 본문이 바뀌어 링크가 줄었으면 남는 인식기를 버린다(블록은 위에서 모두 그려졌다).
    while (_recognizers.length > _linkSeq) {
      _recognizers.removeLast().dispose();
    }
    if (children.length == 1) return children.single;
    return Column(crossAxisAlignment: CrossAxisAlignment.stretch, children: children);
  }

  Widget _block(BuildContext context, MdBlock b, TextStyle base, HarkroomTokens k) => switch (b) {
        MdParagraph(:final text) => _rich(text, base, k),
        MdHeading(:final level, :final text) =>
          _rich(text, base.copyWith(fontWeight: FontWeight.w600, fontSize: level <= 2 ? 16 : 15), k),
        MdCode(:final text, :final language) => CodeBlock(key: _key('md-code'), code: text, language: language),
        MdQuote(:final text) => Container(
            key: _key('md-quote'),
            padding: const EdgeInsets.only(left: 10),
            decoration: BoxDecoration(border: Border(left: BorderSide(color: k.border, width: 3))),
            child: _rich(text, base.copyWith(color: k.fgMuted), k),
          ),
        MdList() => _list(b, base, k, 0),
        MdRule() => Container(
            key: _key('md-rule'),
            height: 1,
            margin: const EdgeInsets.symmetric(vertical: 4),
            color: k.border,
          ),
        MdTable() => _table(b, base, k),
      };

  /// 목록. 중첩 목록은 **항목 안에** 겹쳐 그린다 — 번호가 깊이마다 따로 세고, 글머리표 모양이
  /// 깊이를 말해 준다(• ◦ ▪).
  Widget _list(MdList list, TextStyle base, HarkroomTokens k, int depth) => Column(
        key: _key('md-list'),
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          for (var i = 0; i < list.items.length; i++)
            Padding(
              padding: const EdgeInsets.only(top: 2),
              child: Row(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  SizedBox(
                    width: list.ordered ? 22 : 14,
                    child: Text(list.ordered ? '${list.start + i}.' : _bullets[depth % _bullets.length],
                        style: base.copyWith(color: k.fgMuted)),
                  ),
                  Expanded(
                    child: list.items[i].children.isEmpty
                        ? _rich(list.items[i].text, base, k)
                        : Column(
                            crossAxisAlignment: CrossAxisAlignment.stretch,
                            children: [
                              _rich(list.items[i].text, base, k),
                              for (final c in list.items[i].children) _list(c, base, k, depth + 1),
                            ],
                          ),
                  ),
                ],
              ),
            ),
        ],
      );

  static const _bullets = ['•', '◦', '▪'];

  /// 표. 폰은 좁다 — 칸을 짓눌러 한 글자씩 접지 않고 **표 전체를 옆으로 민다**(코드 블록과 같다).
  /// 대신 칸 하나가 화면을 다 먹지 않게 폭에 상한을 두고, 그 안에서는 줄을 접는다.
  Widget _table(MdTable t, TextStyle base, HarkroomTokens k) {
    final cellStyle = base.copyWith(fontSize: 14, height: 1.35);
    TextAlign alignOf(int c) => switch (t.align[c]) {
          MdAlign.center => TextAlign.center,
          MdAlign.right => TextAlign.right,
          _ => TextAlign.left,
        };
    Widget cell(String text, int c, {bool head = false}) => ConstrainedBox(
          constraints: const BoxConstraints(maxWidth: 240),
          child: Padding(
            padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 6),
            child: _rich(text, head ? cellStyle.copyWith(fontWeight: FontWeight.w600) : cellStyle, k,
                align: alignOf(c)),
          ),
        );
    final grid = SingleChildScrollView(
      key: _key('md-table'),
      scrollDirection: Axis.horizontal,
      child: Table(
        defaultColumnWidth: const IntrinsicColumnWidth(),
        defaultVerticalAlignment: TableCellVerticalAlignment.top,
        border: TableBorder.all(color: k.border),
        children: [
          TableRow(
            decoration: BoxDecoration(color: k.surfaceSunken),
            children: [for (var c = 0; c < t.head.length; c++) cell(t.head[c], c, head: true)],
          ),
          for (final row in t.rows)
            TableRow(children: [for (var c = 0; c < row.length; c++) cell(row[c], c)]),
        ],
      ),
    );
    if (t.omittedRows == 0) return grid;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        grid,
        Padding(
          padding: const EdgeInsets.only(top: 4),
          child: Text(
            context.t.markdownTableMoreRows.replaceAll('{n}', '${t.omittedRows}'),
            key: _key('md-table-more'),
            style: TextStyle(fontSize: HarkroomType.meta, color: k.fgMuted),
          ),
        ),
      ],
    );
  }

  Widget _rich(String text, TextStyle base, HarkroomTokens k, {TextAlign align = TextAlign.start}) {
    final spans = <InlineSpan>[];
    for (final piece in parseInline(text)) {
      switch (piece) {
        case MdText(:final text, :final bold, :final italic, :final strike):
          final style = TextStyle(
            fontWeight: bold ? FontWeight.w600 : null,
            fontStyle: italic ? FontStyle.italic : null,
            decoration: strike ? TextDecoration.lineThrough : null,
            // 한글 취소선(designer f1): 줄이 ㅗ·ㅜ 가로획과 겹쳐 가는 줄이면 보통 글처럼 읽힌다 — 글자를 옅게, 줄을 1.5 로.
            // 데스크톱 입력창·메시지와 같은 값이다.
            color: strike ? k.fgMuted : null,
            decorationThickness: strike ? 1.5 : null,
          );
          // `@handle` 은 **칩**으로 — 사람을 부르는 말이 본문에 묻히면 "나를 불렀나"를 다시
          // 읽어야 한다(사양 3.3). 코드 안의 `@` 는 여기 오지 않는다(코드 조각은 따로다).
          void addText(String seg) {
            var last = 0;
            for (final m in _mention.allMatches(seg)) {
              final at = m.start + m.group(1)!.length;
              if (at > last) spans.add(TextSpan(text: seg.substring(last, at), style: style));
              spans.add(TextSpan(
                text: seg.substring(at, m.end),
                style: style.copyWith(
                  color: k.link,
                  backgroundColor: k.accentSurface,
                  fontWeight: FontWeight.w600,
                ),
              ));
              last = m.end;
            }
            if (last < seg.length) spans.add(TextSpan(text: seg.substring(last), style: style));
          }
          final att = widget.attachmentRefChip;
          var cut = 0;
          if (att != null) {
            for (final m in _bareUuid.allMatches(text)) {
              final chip = att(m.group(0)!.toLowerCase(), m.group(0)!);
              if (chip == null) continue;
              if (m.start > cut) addText(text.substring(cut, m.start));
              spans.add(WidgetSpan(alignment: PlaceholderAlignment.middle, child: DefaultTextStyle.merge(style: style, child: chip)));
              cut = m.end;
            }
          }
          if (cut < text.length) addText(cut == 0 ? text : text.substring(cut));
        case MdInlineCode(:final text):
          spans.add(TextSpan(
            text: text,
            style: TextStyle(
              fontFamily: 'Menlo',
              fontFamilyFallback: const ['Courier'],
              fontSize: 13,
              color: k.accent,
              backgroundColor: k.surfaceRaised,
            ),
          ));
        case MdPlanRef(:final text, :final ref):
          final chip = widget.planRefChip;
          if (chip == null) {
            spans.add(TextSpan(text: text));
          } else {
            spans.add(WidgetSpan(alignment: PlaceholderAlignment.middle, child: chip(ref)));
          }
        case MdLink(:final text, :final messageId) when messageId != null &&
              !piece.labelled &&
              widget.openMessage != null &&
              widget.messageRefChip != null &&
              widget.messageRefChip!(messageId, text, () => unawaited(widget.openMessage!(messageId))) != null:
          spans.add(WidgetSpan(
            alignment: PlaceholderAlignment.middle,
            child: widget.messageRefChip!(messageId, text, () => unawaited(widget.openMessage!(messageId)))!,
          ));
        case MdLink(:final text, :final uri, :final messageId):
          final openable = uri != null || (messageId != null && widget.openMessage != null);
          if (!openable) {
            // 열 수 없는 스킴: **글자만** 남긴다. 누를 수 있게 그리면 사람은 열린다고 믿는다.
            spans.add(TextSpan(text: text));
          } else {
            final i = _linkSeq++;
            if (i == _recognizers.length) _recognizers.add(TapGestureRecognizer());
            final r = _recognizers[i]
              ..onTapDown = ((_) => _setPressed(i))
              ..onTapCancel = (() => _setPressed(null))
              ..onTap = () {
                _setPressed(null);
                _open(piece, i);
              };
            final lit = _pressed == i || _busy == i;
            spans.add(TextSpan(
              text: text,
              recognizer: r,
              style: TextStyle(
                color: k.link,
                decoration: TextDecoration.underline,
                backgroundColor: lit ? linkPressedColor(k, Theme.of(context).brightness) : null,
              ),
              semanticsLabel: text,
            ));
          }
      }
    }
    return Text.rich(TextSpan(style: base, children: spans), textAlign: align);
  }
}

/// 링크의 눌림·이동 중 바탕 — **링크 색을 옅게 깐 면**이다. 중립 `surfaceHover` 는 줄 꾹 누름 강조
/// (`message_tile` 의 InkWell)와 같은 색이라, 링크를 누르면 줄 전체와 링크가 한 색이 되어 링크만 눌린 것이
/// 안 보였다(designer #1415). 멘션 칩(`accentSurface`)과도 다르다. 다크는 링크 색이 밝아 조금 더 진하게 깐다.
Color linkPressedColor(HarkroomTokens k, Brightness b) =>
    k.link.withValues(alpha: b == Brightness.dark ? 0.18 : 0.14);

/// 블록 위젯 [key] 의 종류(`md-table`·`md-list`…). 그 밖의 키면 `null`.
String? mdKind(Key? key) => key is ValueKey<(String, int)> ? key.value.$1 : null;

/// 링크를 열기 전에 **실제 주소**를 보이고 묻는 시트. 호스트를 크게, 전체 주소를 작게 둔다 —
/// 사람이 확인할 것은 "어디로 가는가"이고, 그것은 호스트다.
Future<bool?> showLinkConfirm(BuildContext context, Uri uri) {
  final t = context.t;
  final k = context.tokens;
  return showModalBottomSheet<bool>(
    context: context,
    useRootNavigator: true,
    showDragHandle: true,
    builder: (ctx) => SafeArea(
      child: Padding(
        key: const Key('link-confirm'),
        padding: const EdgeInsets.fromLTRB(HarkroomSize.gutter, 0, HarkroomSize.gutter, 12),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Text(t.linkConfirmTitle, style: TextStyle(fontSize: HarkroomType.meta, color: k.fgMuted)),
            const SizedBox(height: 4),
            Text(uri.host,
                key: const Key('link-confirm-host'),
                style: TextStyle(fontSize: 20, fontWeight: FontWeight.w600, color: k.fg)),
            const SizedBox(height: 4),
            SelectableText(uri.toString(), style: TextStyle(fontSize: HarkroomType.meta, color: k.fgMuted)),
            // 경고는 **해당하는 것마다 한 줄씩** — 둘 다 해당하는데 하나만 보이면 나머지 위험을 모른다.
            for (final (key, text) in [
              if (uri.userInfo.isNotEmpty) ('link-warn-userinfo', t.linkUserInfoWarning),
              if (hostLooksSpoofable(uri)) ('link-warn-nonascii', t.linkNonAsciiWarning),
            ]) ...[
              const SizedBox(height: 8),
              Container(
                key: Key(key),
                width: double.infinity,
                padding: const EdgeInsets.symmetric(horizontal: 8, vertical: 6),
                decoration: BoxDecoration(color: k.warningSurface, borderRadius: BorderRadius.circular(HarkroomRadius.card)),
                child: Text(text, style: TextStyle(fontSize: HarkroomType.meta, color: k.warning)),
              ),
            ],
            const SizedBox(height: 12),
            Row(
              children: [
                Expanded(
                  child: TextButton(
                    key: const Key('link-cancel'),
                    onPressed: () => Navigator.of(ctx).pop(false),
                    child: Text(t.linkConfirmCancel),
                  ),
                ),
                const SizedBox(width: 8),
                // [열기] 는 **테두리 버튼**(개정판) — 확인을 묻는 자리에서 주황으로 칠하면 보지 않고
                // 누르게 된다.
                Expanded(
                  child: OutlinedButton(
                    key: const Key('link-open'),
                    onPressed: () => Navigator.of(ctx).pop(true),
                    child: Text(t.linkConfirmOpen, style: const TextStyle(fontWeight: FontWeight.w600)),
                  ),
                ),
              ],
            ),
          ],
        ),
      ),
    ),
  );
}

/// 펜스 코드 블록. 데스크톱 `MessageBody` 의 `CodeBlock` 과 같은 모양이다 — 머리 줄(왼쪽 언어,
/// 오른쪽 [복사]) + 아래 코드.
///
/// - 버튼은 **머리 줄에 산다.** 코드 위에 겹쳐 띄우면 가로로 미는 긴 명령의 첫 줄을 가린다.
/// - 담는 것은 **화면이 아니라 원문**([code], 파서가 펜스에서 떼어 온 그대로)이다. 가로로 밀려
///   화면 밖에 있는 부분도, 선택 범위와 상관없이 블록 전체가 담긴다.
/// - 누르면 아이콘이 체크로·글자가 「복사됨」으로 1.5초 바뀌고(데스크톱과 같은 시간), 가벼운
///   햅틱과 짧은 토스트가 같이 온다 — 손가락이 버튼을 가려 글자 변화를 못 볼 수 있다.
class CodeBlock extends StatefulWidget {
  const CodeBlock({super.key, required this.code, this.language});

  final String code;
  final String? language;

  @override
  State<CodeBlock> createState() => _CodeBlockState();
}

class _CodeBlockState extends State<CodeBlock> {
  var _copied = false;
  Timer? _revert;

  @override
  void dispose() {
    // 줄은 스크롤하며 사라졌다 생긴다 — 남은 타이머가 사라진 화면에 setState 하지 않게 걷는다.
    _revert?.cancel();
    super.dispose();
  }

  Future<void> _copy() async {
    final t = context.t;
    final messenger = ScaffoldMessenger.maybeOf(context);
    final margin = toastMargin(context);
    try {
      await Clipboard.setData(ClipboardData(text: widget.code));
    } on Object {
      if (mounted) showFailureToast(context, t.messageCopyFailed);
      return;
    }
    HapticFeedback.lightImpact().ignore();
    if (!mounted) return;
    setState(() => _copied = true);
    _revert?.cancel();
    _revert = Timer(const Duration(milliseconds: 1500), () {
      if (mounted) setState(() => _copied = false);
    });
    messenger
      ?..removeCurrentSnackBar()
      ..showSnackBar(SnackBar(
        key: const Key('code-copied'),
        content: Text(t.codeCopiedToast),
        behavior: SnackBarBehavior.floating,
        margin: margin,
        duration: const Duration(seconds: 2),
      ));
  }

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final t = context.t;
    final lang = widget.language;
    final small = TextStyle(fontSize: 12, height: 1.2, color: k.fgSubtle);
    return Container(
      width: double.infinity,
      clipBehavior: Clip.antiAlias,
      decoration: BoxDecoration(
        color: k.surface,
        borderRadius: BorderRadius.circular(HarkroomRadius.row),
        border: Border.all(color: k.border),
      ),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          // 바탕색은 `Material` 이 칠한다 — 색을 `Container` 에 두면 [복사] 의 물결이 그 아래 메시지 줄
          // `Material` 에 그려져 색에 가려진다(누르는 순간 눌림 표시가 안 보였다, designer).
          Material(
            key: const Key('code-head'),
            color: k.surfaceSunken,
            child: Container(
              decoration: BoxDecoration(
                border: Border(bottom: BorderSide(color: k.border)),
              ),
              padding: const EdgeInsets.only(left: 10),
              child: Row(
                children: [
                  // 언어는 표시만 한다(데스크톱과 같다). 없으면 왼쪽이 비고 버튼만 선다.
                  Expanded(
                    child: lang == null
                        ? const SizedBox.shrink()
                        : Text(lang,
                            key: const Key('code-lang'),
                            maxLines: 1,
                            overflow: TextOverflow.ellipsis,
                            style: small.copyWith(fontFamily: 'Menlo', fontFamilyFallback: const ['Courier'])),
                  ),
                  // 이름은 상태와 상관없이 「복사」 — 눌린 뒤 바뀌는 글자만 읽히면 VoiceOver 에는
                  // 버튼 이름이 바뀌는 셈이다(데스크톱 aria-label 과 같은 규율).
                  Semantics(
                    button: true,
                    label: t.codeCopy,
                    excludeSemantics: true,
                    child: InkWell(
                      key: const Key('code-copy'),
                      onTap: _copy,
                      child: ConstrainedBox(
                        // 손가락 표적. 머리 줄을 너무 키우지 않으면서 가로를 넓게 잡는다.
                        constraints: const BoxConstraints(minHeight: 36, minWidth: 64),
                        child: Padding(
                          padding: const EdgeInsets.symmetric(horizontal: 10),
                          child: Row(
                            mainAxisSize: MainAxisSize.min,
                            mainAxisAlignment: MainAxisAlignment.center,
                            children: [
                              Icon(_copied ? Icons.check : Icons.content_copy,
                                  key: Key(_copied ? 'code-copy-done' : 'code-copy-idle'),
                                  size: 14,
                                  color: _copied ? k.success : k.fgSubtle),
                              const SizedBox(width: 4),
                              Text(_copied ? t.codeCopied : t.codeCopy,
                                  style: small.copyWith(color: _copied ? k.success : k.fgSubtle)),
                            ],
                          ),
                        ),
                      ),
                    ),
                  ),
                ],
              ),
            ),
          ),
          // 긴 줄은 **접지 않고 옆으로 민다** — 코드를 접으면 들여쓰기의 뜻이 사라진다.
          SingleChildScrollView(
            scrollDirection: Axis.horizontal,
            padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
            child: SelectableText(
              widget.code,
              style: TextStyle(
                  fontFamily: 'Menlo', fontFamilyFallback: const ['Courier'], fontSize: 13, height: 1.4, color: k.fg),
            ),
          ),
        ],
      ),
    );
  }
}
