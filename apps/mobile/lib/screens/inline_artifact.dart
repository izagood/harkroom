import 'dart:math' as math;

import 'package:flutter/foundation.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/material.dart';
import 'package:webview_flutter/webview_flutter.dart';

import '../api/api_error.dart';
import '../api/models.dart';
import '../i18n/i18n.dart';
import '../state/app_scope.dart';
import '../ui/tokens.dart';
import 'artifact_preview.dart';

/// 글 안 뷰어 — `artifact.publish` 에 `display: "inline"` 으로 올린 HTML 을 **글 안에 바로** 그린다.
/// 데스크톱 `InlineArtifact.tsx`(V2) 와 같은 규칙이다.
///
/// ## 격리
/// - 서버가 inline 버전에는 스크립트 길 없는 CSP 를 단다(V1). 여기서도 WebView 의 **JS 를 끈다**
///   ([inlineJavaScriptMode]) — 두 겹이다. JS 채널은 붙이지 않는다(앱↔페이지 통로 0 개).
/// - 이동은 [decideInlineNavigation] 한 곳이 정한다. 우리가 띄운 첫 로드만 받고, 그 밖은 **전부 막는다**
///   — 글 안 칸에서는 밖(사파리)으로 넘기지도 않는다. 링크를 따라가고 싶으면 [크게 보기]로 연다.
/// - 머리줄(제목·판·크게 보기)은 **WebView 밖에서 앱이 그린다** — 페이지가 앱 화면을 흉내 내도 이 경계는 진짜다.
///
/// ## 크기
/// - 높이는 에이전트 힌트(120~720, 기본 360). 넘치는 내용은 WebView 안에서 스크롤한다.
/// - 폭은 힌트(160~1600) — 글 칸보다 넓으면 칸 폭으로 줄인다. 힌트가 없으면 640(칸이 좁으면 칸 폭).
/// - 바탕은 흰색(페이지가 바탕을 안 정해도 다크 모드에서 글자가 묻히지 않게).
///
/// ## 자원
/// 서명 경로는 칸이 만들어질 때 받는다(60초짜리라 쥐고 있지 않는다). 목록이 칸을 내리면 WebView 도 내려간다.
const int inlineViewerMinHeight = 120;
const int inlineViewerMaxHeight = 720;
const int inlineViewerDefaultHeight = 360;
const int inlineViewerMinWidth = 160;
const int inlineViewerMaxWidth = 1600;
const double inlineViewerDefaultWidth = 640;

/// 글 안 뷰어의 JS 모드 — **꺼짐**. 시험이 이 값을 고정한다.
const JavaScriptMode inlineJavaScriptMode = JavaScriptMode.disabled;

int clampInlineHeight(int? h) =>
    h == null ? inlineViewerDefaultHeight : h.clamp(inlineViewerMinHeight, inlineViewerMaxHeight);

/// 폭 힌트. 없으면 null(→ 기본 폭). 하한만 두고 상한은 글 칸 폭이 정한다([inlineViewerWidth]).
int? clampInlineWidth(int? w) => w?.clamp(inlineViewerMinWidth, inlineViewerMaxWidth);

/// 실제로 그릴 폭 — 칸 폭([available])을 넘지 않는다.
double inlineViewerWidth(int? hint, double available) {
  final w = clampInlineWidth(hint);
  return math.min(w?.toDouble() ?? inlineViewerDefaultWidth, available);
}

/// 글 안 칸의 이동 판정. 첫 로드(정규화해 같은 주소)만 받고 나머지는 전부 막는다 — 밖으로 넘기지 않는다.
bool decideInlineNavigation({
  required String requested,
  required String initial,
  required bool isMainFrame,
  required bool initialLoaded,
}) =>
    decidePreviewNavigation(
      requested: requested,
      initial: initial,
      isMainFrame: isMainFrame,
      initialLoaded: initialLoaded,
    ) ==
    PreviewNavigation.allow;

/// 프레임 자리. 시험은 WebView(플랫폼 뷰) 대신 이것을 바꿔 끼운다.
typedef InlineFrameBuilder = Widget Function(BuildContext context, String url);

enum _Phase { loading, ready, failed }

class InlineArtifactView extends StatefulWidget {
  const InlineArtifactView({super.key, required this.attachment, this.frameBuilder, this.onExpand});

  final AttachmentRow attachment;
  final InlineFrameBuilder? frameBuilder;

  /// 크게 보기. 비면 기존 전체 화면 미리보기([openArtifactPreview]) — 시험만 바꿔 끼운다.
  final void Function(BuildContext context, AttachmentRow attachment)? onExpand;

  @override
  State<InlineArtifactView> createState() => _InlineArtifactViewState();
}

class _InlineArtifactViewState extends State<InlineArtifactView> {
  _Phase _phase = _Phase.loading;
  String? _url;
  bool _started = false;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (!_started) {
      _started = true;
      _load();
    }
  }

  Future<void> _load() async {
    final api = context.app.api;
    if (api == null) {
      setState(() => _phase = _Phase.failed);
      return;
    }
    try {
      final ticket = await api.issuePreview(widget.attachment.id);
      if (!mounted) return;
      setState(() {
        _url = api.previewUrl(ticket.path);
        _phase = _Phase.ready;
      });
    } on ApiError {
      if (mounted) setState(() => _phase = _Phase.failed);
    } on Object {
      if (mounted) setState(() => _phase = _Phase.failed);
    }
  }

  @override
  Widget build(BuildContext context) {
    final t = context.t;
    final theme = Theme.of(context);
    final ref = widget.attachment.artifact!;
    final height = clampInlineHeight(ref.height).toDouble();
    final version = ref.version > 1
        ? t.artifactVersionWithPrev.replaceAll('{v}', '${ref.version}').replaceAll('{prev}', '${ref.version - 1}')
        : t.artifactVersion.replaceAll('{v}', '${ref.version}');
    return LayoutBuilder(builder: (context, constraints) {
      final width = inlineViewerWidth(ref.width, constraints.maxWidth);
      // 부모가 폭을 꽉 조여도 힌트 폭을 지키도록 왼쪽에 붙여 느슨하게 둔다.
      return Align(
        alignment: AlignmentDirectional.topStart,
        heightFactor: 1,
        child: Container(
        key: Key('inline-artifact-${widget.attachment.id}'),
        width: width,
        clipBehavior: Clip.antiAlias,
        decoration: BoxDecoration(
          color: theme.colorScheme.surface,
          border: Border.all(color: theme.dividerColor),
          borderRadius: BorderRadius.circular(HarkroomRadius.card),
        ),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            // 머리줄 — 앱이 그린다. 누르면 기존 전체 화면 미리보기로 크게 본다.
            Semantics(
              button: true,
              label: '${t.artifactOpen} ${ref.title}',
              child: InkWell(
                key: const Key('inline-artifact-expand'),
                onTap: () => (widget.onExpand ?? openArtifactPreview)(context, widget.attachment),
                child: Padding(
                  padding: const EdgeInsets.fromLTRB(12, 6, 8, 6),
                  child: Row(children: [
                    Expanded(
                      child: Text(ref.title,
                          key: const Key('inline-artifact-title'),
                          overflow: TextOverflow.ellipsis,
                          style: theme.textTheme.bodySmall?.copyWith(color: theme.colorScheme.onSurface)),
                    ),
                    const SizedBox(width: 8),
                    Text(version, style: theme.textTheme.bodySmall),
                    const SizedBox(width: 4),
                    ExcludeSemantics(child: Icon(Icons.open_in_full, size: 16, color: theme.hintColor)),
                  ]),
                ),
              ),
            ),
            Divider(height: 1, thickness: 1, color: theme.dividerColor),
            SizedBox(
              key: const Key('inline-artifact-box'),
              height: height,
              child: ColoredBox(
                color: Colors.white,
                child: switch (_phase) {
                  _Phase.ready => (widget.frameBuilder ?? _defaultFrame)(context, _url!),
                  _Phase.loading => Center(
                      child: Text(t.artifactLoading,
                          key: const Key('inline-artifact-state-loading'), style: const TextStyle(color: Colors.black54))),
                  _Phase.failed => Center(
                      child: Text(t.artifactFailed,
                          key: const Key('inline-artifact-state-failed'),
                          textAlign: TextAlign.center,
                          style: const TextStyle(color: Colors.black54))),
                },
              ),
            ),
          ],
        ),
      ));
    });
  }

  Widget _defaultFrame(BuildContext context, String url) => _InlineWebView(key: ValueKey(url), url: url);
}

class _InlineWebView extends StatefulWidget {
  const _InlineWebView({super.key, required this.url});

  final String url;

  @override
  State<_InlineWebView> createState() => _InlineWebViewState();
}

class _InlineWebViewState extends State<_InlineWebView> {
  late final WebViewController _controller;
  bool _initialLoaded = false;

  @override
  void initState() {
    super.initState();
    _controller = WebViewController()
      ..setJavaScriptMode(inlineJavaScriptMode)
      ..setBackgroundColor(Colors.white)
      ..setNavigationDelegate(NavigationDelegate(
        onNavigationRequest: (request) => decideInlineNavigation(
          requested: request.url,
          initial: widget.url,
          isMainFrame: request.isMainFrame,
          initialLoaded: _initialLoaded,
        )
            ? NavigationDecision.navigate
            : NavigationDecision.prevent,
        onPageFinished: (_) => _initialLoaded = true,
      ))
      ..loadRequest(Uri.parse(widget.url));
  }

  // 칸 안에서 끌면 안쪽이 스크롤된다(넘치는 내용은 안에서 본다). 칸 밖을 끌면 글 목록이 스크롤된다.
  static final _gestures = <Factory<OneSequenceGestureRecognizer>>{
    Factory<VerticalDragGestureRecognizer>(VerticalDragGestureRecognizer.new),
    Factory<HorizontalDragGestureRecognizer>(HorizontalDragGestureRecognizer.new),
  };

  @override
  Widget build(BuildContext context) => WebViewWidget(controller: _controller, gestureRecognizers: _gestures);
}
