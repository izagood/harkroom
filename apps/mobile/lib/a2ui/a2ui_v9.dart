/// 카탈로그 v9 — A2UI 기본 카탈로그의 나머지 표시·배치 6개(List·Tabs·Modal·Icon·Video·AudioPlayer) 모바일 그림.
///
/// 두 입구가 같은 위젯을 쓴다: 누를 것 없는 그림(라이브러리를 거치는 [A2uiView])과 버튼이 섞인 카드([CardUiView]).
/// 그래서 위젯은 자식을 **이미 만든 위젯**으로 받는다 — 노드를 어떻게 푸는지는 입구가 정한다.
///
/// 안전(#2793 security 조건):
/// ① Video·AudioPlayer·포스터는 첨부 id 로 **기존 첨부 받기 길**(`/attachments/:id` + 로그인 헤더)에서만 받는다.
///    원격 URL·`data:` 칸이 없다. 영상·소리는 사람이 [재생]을 누른 뒤에야 받는다.
/// ② svgPath 는 그리기 직전에 글자 규칙·길이를 한 번 더 보고, 경로 해석기(path_parsing)로 [Path] 만 만든다 — 마크업이 없다.
/// ③ Tabs 고르기·Modal 열고 닫기는 이 화면의 상태뿐이고 서버로 보내지 않는다.
/// ④ 자동 재생 없음. 누른 뒤 한 번 받아 그 누름을 잇는 `play()` 만 부른다.
library;

import 'dart:async';
import 'dart:io' show File;
import 'dart:ui' show SemanticsRole;

import 'package:flutter/gestures.dart' show kTouchSlop;
import 'package:flutter/material.dart';
import 'package:path_parsing/path_parsing.dart';
import 'package:video_player/video_player.dart';

import '../api/api_client.dart';
import '../i18n/i18n.dart';
import '../state/app_scope.dart';
import '../ui/tokens.dart';
import 'a2ui_media_file.dart';
import 'a2ui_view.dart' show A2uiMessageScope;

// ---------------------------------------------------------------------------------------------------------------
// List
// ---------------------------------------------------------------------------------------------------------------

/// v9 List: 세로는 8 간격으로 쌓고, 가로는 줄을 바꾸지 않고 옆으로 민다(데스크톱과 같다).
class A2uiList extends StatelessWidget {
  const A2uiList({super.key, required this.children, this.direction, this.align});
  final List<Widget> children;
  final Object? direction;
  final Object? align;

  @override
  Widget build(BuildContext context) {
    if (direction == 'horizontal') {
      // 가로 줄은 자식에게 폭 제한을 주지 않는다(옆으로 미는 줄) — 그대로 두면 꽉 찬 폭 버튼·Expanded·16:9 상자가 무한 폭에서
      // 깨진다(designer #2796 막힘 2). 그래서 칸마다 화면 폭 80% 를 넘지 않게 묶고([A2uiHorizontalScope] 아래에서는 버튼·
      // 열기 자리가 꽉 찬 폭 대신 제 폭으로 그린다 — 「[예] [아니오]」가 한 줄에 나란히).
      final cap = MediaQuery.sizeOf(context).width * 0.8;
      return SingleChildScrollView(
        scrollDirection: Axis.horizontal,
        primary: false,
        child: A2uiHorizontalScope(
          on: true,
          child: Row(
            crossAxisAlignment: switch (align) {
              'center' => CrossAxisAlignment.center,
              'end' => CrossAxisAlignment.end,
              _ => CrossAxisAlignment.start,
            },
            children: [
              for (var i = 0; i < children.length; i++) ...[
                if (i > 0) const SizedBox(width: 8),
                ConstrainedBox(constraints: BoxConstraints(maxWidth: cap), child: children[i]),
              ],
            ],
          ),
        ),
      );
    }
    return Column(
      crossAxisAlignment: switch (align) {
        'start' => CrossAxisAlignment.start,
        'center' => CrossAxisAlignment.center,
        'end' => CrossAxisAlignment.end,
        _ => CrossAxisAlignment.stretch,
      },
      mainAxisSize: MainAxisSize.min,
      children: [
        for (var i = 0; i < children.length; i++) ...[if (i > 0) const SizedBox(height: 8), children[i]],
      ],
    );
  }
}

/// 가로 List 칸 안이면 true — 버튼·Modal 열기 자리가 꽉 찬 폭(`double.infinity`) 대신 제 폭으로 그린다.
/// Modal 겹창 안은 다시 false 로 덮는다(시트는 화면 폭이라 꽉 찬 폭 버튼이 맞다).
class A2uiHorizontalScope extends InheritedWidget {
  const A2uiHorizontalScope({super.key, required this.on, required super.child});
  final bool on;

  static bool of(BuildContext context) => context.dependOnInheritedWidgetOfExactType<A2uiHorizontalScope>()?.on ?? false;

  @override
  bool updateShouldNotify(A2uiHorizontalScope old) => old.on != on;
}

// ---------------------------------------------------------------------------------------------------------------
// Tabs
// ---------------------------------------------------------------------------------------------------------------

/// v9 Tabs: 첫 탭을 먼저 보이고, 고른 탭의 자식만 만든다. 고르기는 이 화면 안의 상태뿐이다(③).
class A2uiTabs extends StatefulWidget {
  const A2uiTabs({super.key, required this.titles, required this.buildTab});
  final List<String> titles;
  final Widget Function(int index) buildTab;

  @override
  State<A2uiTabs> createState() => _A2uiTabsState();
}

class _A2uiTabsState extends State<A2uiTabs> {
  int _at = 0;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final at = _at < widget.titles.length ? _at : 0;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      mainAxisSize: MainAxisSize.min,
      children: [
        DecoratedBox(
          decoration: BoxDecoration(border: Border(bottom: BorderSide(color: k.border))),
          child: SingleChildScrollView(
            scrollDirection: Axis.horizontal,
            primary: false,
            child: Semantics(
              role: SemanticsRole.tabBar,
              container: true,
              explicitChildNodes: true,
              child: Row(
              children: [
                for (var i = 0; i < widget.titles.length; i++)
                  // n5 — 화면 읽기에 「탭 i/n, 선택됨」을 알린다(모바일엔 Home/End 키가 없어 역할·순서 표시까지만).
                  Semantics(
                    role: SemanticsRole.tab,
                    selected: i == at,
                    container: true,
                    hint: context.t.a2uiTabOf(i + 1, widget.titles.length),
                    child: InkWell(
                      key: Key('a2ui-tab-$i'),
                      onTap: () => setState(() => _at = i),
                      child: Container(
                        constraints: const BoxConstraints(minHeight: 44),
                        padding: const EdgeInsets.symmetric(horizontal: 12),
                        alignment: Alignment.center,
                        decoration: BoxDecoration(
                          border: Border(
                            bottom: BorderSide(color: i == at ? k.accent : Colors.transparent, width: 2),
                          ),
                        ),
                        child: Text(
                          widget.titles[i],
                          style: TextStyle(
                            color: i == at ? k.fg : k.fgMuted,
                            fontWeight: i == at ? FontWeight.w600 : null,
                          ),
                        ),
                      ),
                    ),
                  ),
              ],
            ),
            ),
          ),
        ),
        const SizedBox(height: 8),
        Semantics(
          role: SemanticsRole.tabPanel,
          container: true,
          child: KeyedSubtree(key: ValueKey('a2ui-tab-body-$at'), child: widget.buildTab(at)),
        ),
      ],
    );
  }
}

// ---------------------------------------------------------------------------------------------------------------
// Modal
// ---------------------------------------------------------------------------------------------------------------

/// v9 Modal: trigger 는 제자리에 그리고, 누르면 화면 가운데에 창이 뜬다. 머리에 「{에이전트}이(가) 보낸 창」 —
/// 앱이 띄운 창과 헷갈리지 않게. 열고 닫기는 이 화면 안에서만(③).
///
/// 겹창은 [OverlayPortal] 의 루트 겹층([OverlayChildLocation.rootOverlay])에 띄운다 — 새 경로(route)가 아니라서
/// 그림의 상속 범위(라이브러리 표면·글 범위·테마)를 그대로 물려받고, 탭 바보다 위에 온다(탭 안 Navigator 의 겹층에
/// 그리면 홈 탭 바가 창을 덮는다). 여백은 그림 자리의 MediaQuery 가 아니라 **화면(View)의 안전 영역**으로 잡는다 —
/// 탭 안쪽 MediaQuery 는 아래 여백이 지워져 있어 홈 인디케이터에 붙는다. 뒤로 가기·바깥 누르기·[닫기]로 닫힌다.
class A2uiModal extends StatefulWidget {
  const A2uiModal({super.key, required this.trigger, required this.buildContent, this.from, this.buttonLike = false});
  final Widget trigger;
  final WidgetBuilder buildContent;

  /// trigger 아래(자손 포함)에 Button·ChoicePicker 가 있어 이미 [A2uiModalOpenLabel](⧉ 달린 열기 자리)로 그려졌다 — 표지를 겹쳐 달지 않는다.
  /// 아니면(글자·아이콘 등) trigger 뒤에 ⧉ 열기 표지를 단다(designer #2794 고칠 것 2).
  final bool buttonLike;

  /// 보낸 에이전트 이름. 모르면 「에이전트가 보낸 창」.
  final String? from;

  @override
  State<A2uiModal> createState() => _A2uiModalState();
}

class _A2uiModalState extends State<A2uiModal> {
  final _overlay = OverlayPortalController(debugLabel: 'a2ui Modal');
  Offset? _down;

  void _open() {
    if (_overlay.isShowing) return;
    setState(_overlay.show);
  }

  void _close() {
    if (!_overlay.isShowing || !mounted) return;
    setState(_overlay.hide);
  }

  @override
  Widget build(BuildContext context) {
    return OverlayPortal(
      controller: _overlay,
      overlayLocation: OverlayChildLocation.rootOverlay,
      overlayChildBuilder: (overlayContext) => _sheet(overlayContext),
      child: PopScope(
        canPop: !_overlay.isShowing,
        onPopInvokedWithResult: (didPop, _) {
          if (!didPop) _close();
        },
        // 누름 경쟁에 끼지 않는 [Listener] — trigger 가 Button 이면 그 버튼이 탭을 가져가도 창은 열린다.
        // 끌기(스크롤)는 열지 않는다: 손을 뗀 자리가 누른 자리에서 18 안일 때만.
        child: Listener(
          key: const Key('a2ui-modal-trigger'),
          behavior: HitTestBehavior.translucent,
          onPointerDown: (e) => _down = e.position,
          onPointerUp: (e) {
            final d = _down;
            _down = null;
            if (d != null && (e.position - d).distance < kTouchSlop) _open();
          },
          onPointerCancel: (_) => _down = null,
          child: Semantics(
            button: true,
            hint: context.t.a2uiModalOpenHint,
            onTap: _open,
            child: widget.buttonLike
                ? widget.trigger
                // n11 — 글자·아이콘 trigger 도 누르는 자리 높이 44.
                : ConstrainedBox(
                    constraints: const BoxConstraints(minHeight: 44),
                    child: Row(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      Flexible(child: widget.trigger),
                      const SizedBox(width: 4),
                      ExcludeSemantics(
                        child: Icon(Icons.open_in_new, key: const Key('a2ui-modal-open-mark'), size: 14, color: context.tokens.fgMuted),
                      ),
                    ],
                  ),
                  ),
          ),
        ),
      ),
    );
  }

  Widget _sheet(BuildContext context) {
    final k = context.tokens;
    final t = context.t;
    final from = widget.from;
    final title = from != null && from.isNotEmpty ? t.a2uiModalFrom(from) : t.a2uiModalFromAgent;
    // 화면 전체의 안전 영역(상태 표시줄·홈 인디케이터·키보드). 그림 자리의 MediaQuery 는 탭 안이라 아래 여백이 0 이다.
    final view = MediaQueryData.fromView(View.of(context));
    final inset = EdgeInsets.fromLTRB(
      view.padding.left + 16,
      view.padding.top + 16,
      view.padding.right + 16,
      (view.viewInsets.bottom > view.padding.bottom ? view.viewInsets.bottom : view.padding.bottom) + 16,
    );
    // 화면 읽기: 창이 떠 있는 동안 그 뒤 글 화면은 읽히지 않는다(BlockSemantics) — 바깥 「닫기」와 창만 남는다.
    return BlockSemantics(
      child: Stack(
        children: [
          Positioned.fill(
            child: Semantics(
              label: t.a2uiModalClose,
              button: true,
              onTap: _close,
              child: GestureDetector(
                key: const Key('a2ui-modal-barrier'),
                onTap: _close,
                behavior: HitTestBehavior.opaque,
                child: const ColoredBox(color: Color(0x66000000)),
              ),
            ),
          ),
          Positioned.fill(
            child: Padding(
              padding: inset,
              child: Center(
                child: ConstrainedBox(
                  constraints: const BoxConstraints(maxWidth: 480),
                  child: Semantics(
                    scopesRoute: true,
                    namesRoute: true,
                    explicitChildNodes: true,
                    label: title,
                    child: Material(
                      key: const Key('a2ui-modal-sheet'),
                      color: k.surfaceRaised,
                      elevation: 6,
                      clipBehavior: Clip.antiAlias,
                      borderRadius: BorderRadius.circular(12),
                      child: Column(
                        mainAxisSize: MainAxisSize.min,
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        children: [
                          Padding(
                            padding: const EdgeInsets.fromLTRB(16, 4, 4, 0),
                            child: Row(
                              children: [
                                Expanded(
                                  child: Semantics(
                                    header: true,
                                    child: Text(
                                      title,
                                      key: const Key('a2ui-modal-title'),
                                      maxLines: 1,
                                      overflow: TextOverflow.ellipsis,
                                      style: TextStyle(color: k.fgMuted, fontWeight: FontWeight.w600),
                                    ),
                                  ),
                                ),
                                IconButton(
                                  key: const Key('a2ui-modal-close'),
                                  tooltip: t.a2uiModalClose,
                                  onPressed: _close,
                                  icon: Icon(Icons.close, color: k.fgMuted),
                                ),
                              ],
                            ),
                          ),
                          Divider(height: 1, thickness: 1, color: k.border),
                          Flexible(
                            child: SingleChildScrollView(
                              padding: const EdgeInsets.all(16),
                              child: A2uiHorizontalScope(on: false, child: Builder(builder: widget.buildContent)),
                            ),
                          ),
                        ],
                      ),
                    ),
                  ),
                ),
              ),
            ),
          ),
        ],
      ),
    );
  }
}

/// Modal trigger 칸 아래의 Button·ChoicePicker — 라벨만 빌린 중립 outline 「열기 자리」(라벨 + ⧉).
///
/// 누를 수 있는 위젯이 아니다(버튼·제스처 없음): 누름은 바깥 trigger([A2uiModal]) 하나만 받는다 — 대화형 겹침이 없다.
/// 서버 누름 길·접힘·✓ 상태 줄을 타지 않으므로 창을 닫은 뒤에도 그대로 남아 다시 열 수 있다(designer #2794 고칠 것 1).
class A2uiModalOpenLabel extends StatelessWidget {
  const A2uiModalOpenLabel({super.key, required this.label});
  final String label;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    return Container(
      constraints: const BoxConstraints(minHeight: 44),
      // 가로 List 칸 안에서는 제 폭(막힘 2), 그 밖에서는 카드 버튼처럼 꽉 찬 폭.
      width: A2uiHorizontalScope.of(context) ? null : double.infinity,
      padding: const EdgeInsets.symmetric(horizontal: 12),
      decoration: BoxDecoration(
        border: Border.all(color: k.fgSubtle),
        borderRadius: BorderRadius.circular(HarkroomRadius.row),
      ),
      child: Row(
        mainAxisSize: MainAxisSize.min,
        mainAxisAlignment: MainAxisAlignment.center,
        children: [
          Flexible(child: Text(label, style: TextStyle(color: k.fg, fontWeight: FontWeight.w500), overflow: TextOverflow.ellipsis)),
          const SizedBox(width: 6),
          ExcludeSemantics(child: Icon(Icons.open_in_new, key: const Key('a2ui-modal-open-label-mark'), size: 16, color: k.fgMuted)),
        ],
      ),
    );
  }
}

// ---------------------------------------------------------------------------------------------------------------
// Icon
// ---------------------------------------------------------------------------------------------------------------

/// v9 Icon 표준 이름 → Material 아이콘(이미 앱에 있는 글꼴 — 원격 받기 없음).
const a2uiIconData = <String, IconData>{
  'accountCircle': Icons.account_circle_outlined,
  'add': Icons.add,
  'arrowBack': Icons.arrow_back,
  'arrowForward': Icons.arrow_forward,
  'attachFile': Icons.attach_file,
  'calendarToday': Icons.calendar_today_outlined,
  'call': Icons.call_outlined,
  'camera': Icons.camera_alt_outlined,
  'check': Icons.check,
  'close': Icons.close,
  'delete': Icons.delete_outline,
  'download': Icons.download,
  'edit': Icons.edit_outlined,
  'event': Icons.event_outlined,
  'error': Icons.error_outline,
  'fastForward': Icons.fast_forward_outlined,
  'favorite': Icons.favorite,
  'favoriteOff': Icons.favorite_border,
  'folder': Icons.folder_outlined,
  'help': Icons.help_outline,
  'home': Icons.home_outlined,
  'info': Icons.info_outline,
  'locationOn': Icons.location_on_outlined,
  'lock': Icons.lock_outline,
  'lockOpen': Icons.lock_open_outlined,
  'mail': Icons.mail_outline,
  'menu': Icons.menu,
  'moreVert': Icons.more_vert,
  'moreHoriz': Icons.more_horiz,
  'notificationsOff': Icons.notifications_off_outlined,
  'notifications': Icons.notifications_outlined,
  'pause': Icons.pause,
  'payment': Icons.payment_outlined,
  'person': Icons.person_outline,
  'phone': Icons.phone_outlined,
  'photo': Icons.photo_outlined,
  'play': Icons.play_arrow,
  'print': Icons.print_outlined,
  'refresh': Icons.refresh,
  'rewind': Icons.fast_rewind_outlined,
  'search': Icons.search,
  'send': Icons.send_outlined,
  'settings': Icons.settings_outlined,
  'share': Icons.share_outlined,
  'shoppingCart': Icons.shopping_cart_outlined,
  'skipNext': Icons.skip_next,
  'skipPrevious': Icons.skip_previous,
  'star': Icons.star,
  'starHalf': Icons.star_half,
  'starOff': Icons.star_border,
  'stop': Icons.stop,
  'upload': Icons.upload,
  'visibility': Icons.visibility_outlined,
  'visibilityOff': Icons.visibility_off_outlined,
  'volumeDown': Icons.volume_down_outlined,
  'volumeMute': Icons.volume_mute_outlined,
  'volumeOff': Icons.volume_off_outlined,
  'volumeUp': Icons.volume_up_outlined,
  'warning': Icons.warning_amber_outlined,
};

final _svgPathRe = RegExp(r'^[MmLlHhVvCcSsQqTtAaZzEe0-9.,+\- ]+$');

/// svgPath 를 [Path] 로 — 글자 규칙·4000자를 그리기 직전에 다시 보고(②), 어긋나거나 해석이 안 되면 null.
Path? a2uiSvgPath(Object? d) {
  if (d is! String || d.isEmpty || d.length > 4000 || !_svgPathRe.hasMatch(d)) return null;
  final b = _PathBuilder();
  try {
    writeSvgPathDataToPath(d, b);
    // path_parsing 은 잘못된 경로를 StateError 로 알린다.
    // ignore: avoid_catching_errors
  } on StateError {
    return null;
  } on FormatException {
    return null;
  }
  return b.path;
}

class _PathBuilder extends PathProxy {
  final Path path = Path();
  @override
  void moveTo(double x, double y) => path.moveTo(x, y);
  @override
  void lineTo(double x, double y) => path.lineTo(x, y);
  @override
  void cubicTo(double x1, double y1, double x2, double y2, double x3, double y3) =>
      path.cubicTo(x1, y1, x2, y2, x3, y3);
  @override
  void close() => path.close();
}

/// v9 Icon: 글 크기에 맞춘 정사각(20), 색은 본문 흐린 색. 그릴 수 없는 svgPath 는 빈 칸.
class A2uiIcon extends StatelessWidget {
  const A2uiIcon({super.key, required this.name});
  final Object? name;

  @override
  Widget build(BuildContext context) {
    final color = context.tokens.fgMuted;
    const size = 20.0;
    final n = name;
    // n4 — 표준 이름은 장식이다: 영문 이름(`accountCircle`)을 화면 읽기가 읽지 않게 뺀다.
    if (n is String) return ExcludeSemantics(child: Icon(a2uiIconData[n] ?? Icons.help_outline, size: size, color: color));
    if (n is Map) {
      final p = a2uiSvgPath(n['svgPath']);
      if (p == null) return const SizedBox.square(key: Key('a2ui-icon-empty'), dimension: size);
      return SizedBox.square(
        key: const Key('a2ui-icon-path'),
        dimension: size,
        child: CustomPaint(painter: _PathPainter(p, color)),
      );
    }
    return const SizedBox.square(dimension: size);
  }
}

class _PathPainter extends CustomPainter {
  _PathPainter(this.path, this.color);
  final Path path;
  final Color color;

  @override
  void paint(Canvas canvas, Size size) {
    canvas
      ..clipRect(Offset.zero & size)
      ..scale(size.width / 24, size.height / 24)
      ..drawPath(path, Paint()..color = color);
  }

  @override
  bool shouldRepaint(_PathPainter old) => !identical(path, old.path) || color != old.color;
}

// ---------------------------------------------------------------------------------------------------------------
// Video · AudioPlayer
// ---------------------------------------------------------------------------------------------------------------

/// 시험이 바꿔 넣는다 — 실제 재생기 대신. 앱은 쓰지 않는다.
@visibleForTesting
VideoPlayerController Function(File file)? a2uiMediaControllerForTest;

/// 시험이 바꿔 넣는다 — 첨부 받기 대신. 앱은 쓰지 않는다.
@visibleForTesting
Future<File> Function(ApiClient api, String attachmentId)? a2uiMediaFetchForTest;

ApiClient? _apiOf(BuildContext context) {
  final scope = A2uiMessageScope.maybeOf(context);
  final app = context.getInheritedWidgetOfExactType<AppScope>()?.notifier;
  return scope?.api ?? app?.api;
}

/// 누른 뒤에만 첨부 길에서 받아 한 번 `play()` 하는 재생기 상태(Video·Audio 공용).
///
/// 첨부 주소를 재생기에 직접 넘기지 않는다 — iOS 재생기는 Range(206)를 요구하는데 첨부 길은 200 전체만 낸다.
/// 데스크톱처럼 통째로 받아(로그인 헤더) 확장자 붙은 임시 파일로 연다([a2uiMediaFile]).
mixin _TapToLoad<T extends StatefulWidget> on State<T> {
  VideoPlayerController? controller;
  bool loading = false;
  bool failed = false;

  String get attachmentId;

  Future<void> load() async {
    if (loading || controller != null) return;
    final api = _apiOf(context);
    if (api == null) {
      setState(() => failed = true);
      return;
    }
    setState(() {
      loading = true;
      failed = false;
    });
    VideoPlayerController? c;
    try {
      final file = await (a2uiMediaFetchForTest ?? a2uiMediaFile)(api, attachmentId);
      if (!mounted) return;
      c = a2uiMediaControllerForTest?.call(file) ?? VideoPlayerController.file(file);
      await c.initialize();
      if (!mounted) {
        unawaited(c.dispose());
        return;
      }
      c.addListener(_tick);
      setState(() {
        controller = c;
        loading = false;
      });
      // 사람이 방금 누른 [재생]을 잇는 한 번 — 자동 재생이 아니다(④).
      unawaited(c.play());
    } catch (_) {
      if (c != null) unawaited(c.dispose());
      if (mounted) {
        setState(() {
          loading = false;
          failed = true;
        });
      }
    }
  }

  void toggle() {
    final c = controller;
    if (c == null) return;
    c.value.isPlaying ? c.pause() : c.play();
  }

  void _tick() {
    if (mounted) setState(() {});
  }

  @override
  void dispose() {
    controller?.removeListener(_tick);
    unawaited(controller?.dispose());
    super.dispose();
  }
}

Widget _failedLine(BuildContext context) {
  final k = context.tokens;
  return Row(
    key: const Key('a2ui-media-failed'),
    mainAxisSize: MainAxisSize.min,
    children: [
      Icon(Icons.error_outline, size: 16, color: k.fgMuted),
      const SizedBox(width: 6),
      Flexible(child: Text(context.t.a2uiMediaFailed, style: TextStyle(color: k.fgMuted))),
    ],
  );
}

/// v9 Video: 포스터(있으면)만 먼저 첨부 길로 받고, 영상은 [재생]을 누른 뒤에 받는다. 16:9 상자, 칸 폭에 맞춘다.
class A2uiVideo extends StatefulWidget {
  const A2uiVideo({super.key, required this.c});
  final Map<String, Object?> c;

  @override
  State<A2uiVideo> createState() => _A2uiVideoState();
}

class _A2uiVideoState extends State<A2uiVideo> with _TapToLoad<A2uiVideo> {
  @override
  String get attachmentId => widget.c['attachmentId'] as String;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final t = context.t;
    final desc = widget.c['description'] as String?;
    final label = t.a2uiMediaPlay(desc ?? t.a2uiMediaVideo);
    final c = controller;
    Widget body;
    if (c != null) {
      final ratio = c.value.aspectRatio > 0 ? c.value.aspectRatio : 16 / 9;
      body = GestureDetector(
        key: const Key('a2ui-video-player'),
        onTap: toggle,
        child: Stack(
          alignment: Alignment.center,
          children: [
            AspectRatio(aspectRatio: ratio, child: VideoPlayer(c)),
            if (!c.value.isPlaying) const _PlayBadge(),
          ],
        ),
      );
    } else {
      final poster = widget.c['posterAttachmentId'] as String?;
      final api = _apiOf(context);
      body = AspectRatio(
        aspectRatio: 16 / 9,
        child: Semantics(
          button: true,
          label: label,
          excludeSemantics: true,
          child: InkWell(
            key: const Key('a2ui-video-play'),
            onTap: failed ? null : load,
            child: Stack(
              fit: StackFit.expand,
              children: [
                ColoredBox(color: k.surfaceSunken),
                if (poster != null && api != null)
                  Image.network(
                    api.attachmentUrl(poster),
                    key: const Key('a2ui-video-poster'),
                    headers: api.authHeaders,
                    fit: BoxFit.cover,
                    errorBuilder: (_, _, _) => const SizedBox.shrink(),
                  ),
                Center(
                  child: failed
                      ? _failedLine(context)
                      : _PlayBadge(loading: loading),
                ),
              ],
            ),
          ),
        ),
      );
    }
    final clip = ClipRRect(key: Key('a2ui-video-${widget.c['id']}'), borderRadius: BorderRadius.circular(6), child: body);
    if (desc == null || desc.isEmpty) return clip;
    // n13 — 설명은 화면에도 아래 muted 한 줄로(데스크톱과 같다). 화면 읽기는 이미 [재생] 이름으로 읽으니 겹쳐 읽지 않는다.
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      mainAxisSize: MainAxisSize.min,
      children: [
        clip,
        const SizedBox(height: 4),
        ExcludeSemantics(
          child: Text(desc, key: const Key('a2ui-video-description'), style: TextStyle(fontSize: 12, color: k.fgMuted)),
        ),
      ],
    );
  }
}

class _PlayBadge extends StatelessWidget {
  const _PlayBadge({this.loading = false});

  /// n3 — 받는 동안 재생 원 안에 스피너(큰 영상에서 눌러도 반응이 없어 보이지 않게).
  final bool loading;

  @override
  Widget build(BuildContext context) => Container(
        width: 48,
        height: 48,
        alignment: Alignment.center,
        decoration: const BoxDecoration(color: Color(0x99000000), shape: BoxShape.circle),
        child: loading
            ? const SizedBox.square(
                key: Key('a2ui-media-loading'),
                dimension: 24,
                child: CircularProgressIndicator(strokeWidth: 2, color: Color(0xFFFFFFFF)),
              )
            : const Icon(Icons.play_arrow, color: Color(0xFFFFFFFF), size: 28),
      );
}

/// v9 AudioPlayer: 한 줄 — [재생] 단추·이름·진행 막대. 누른 뒤에만 받는다. 실패하면 「첨부를 받지 못했습니다」 한 줄.
class A2uiAudio extends StatefulWidget {
  const A2uiAudio({super.key, required this.c});
  final Map<String, Object?> c;

  @override
  State<A2uiAudio> createState() => _A2uiAudioState();
}

class _A2uiAudioState extends State<A2uiAudio> with _TapToLoad<A2uiAudio> {
  @override
  String get attachmentId => widget.c['attachmentId'] as String;

  @override
  Widget build(BuildContext context) {
    final k = context.tokens;
    final t = context.t;
    final desc = widget.c['description'] as String?;
    final name = desc ?? t.a2uiMediaAudio;
    // n14 — 실패해도 어느 오디오였는지 이름을 남기고, 그 아래에 실패 줄.
    if (failed) {
      return Container(
        key: Key('a2ui-audio-${widget.c['id']}'),
        padding: const EdgeInsets.symmetric(horizontal: 12, vertical: 8),
        decoration: BoxDecoration(color: k.surfaceSunken, borderRadius: BorderRadius.circular(6)),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          mainAxisSize: MainAxisSize.min,
          children: [
            Text(name, key: const Key('a2ui-audio-name'), maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(color: k.fg)),
            const SizedBox(height: 4),
            _failedLine(context),
          ],
        ),
      );
    }
    final c = controller;
    final playing = c?.value.isPlaying ?? false;
    final dur = c?.value.duration.inMilliseconds ?? 0;
    final pos = c?.value.position.inMilliseconds ?? 0;
    return Container(
      key: Key('a2ui-audio-${widget.c['id']}'),
      padding: const EdgeInsets.symmetric(horizontal: 4, vertical: 4),
      decoration: BoxDecoration(
        color: k.surfaceSunken,
        borderRadius: BorderRadius.circular(6),
      ),
      child: Row(
        children: [
          IconButton(
            key: const Key('a2ui-audio-play'),
            tooltip: t.a2uiMediaPlay(name),
            onPressed: loading ? null : (c == null ? load : toggle),
            icon: loading
                ? const SizedBox.square(key: Key('a2ui-media-loading'), dimension: 20, child: CircularProgressIndicator(strokeWidth: 2))
                : Icon(playing ? Icons.pause : Icons.play_arrow, color: k.fg),
          ),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              mainAxisSize: MainAxisSize.min,
              children: [
                Text(name, maxLines: 1, overflow: TextOverflow.ellipsis, style: TextStyle(color: k.fg)),
                const SizedBox(height: 4),
                LinearProgressIndicator(
                  value: dur > 0 ? (pos / dur).clamp(0.0, 1.0) : 0,
                  minHeight: 3,
                  backgroundColor: k.border,
                  color: k.fgMuted,
                ),
              ],
            ),
          ),
          const SizedBox(width: 8),
        ],
      ),
    );
  }
}
