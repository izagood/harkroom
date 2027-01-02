/// 화면에 나가는 **모든 문자열의 목록**. 계획서 §7-2 의 결정을 코드로 세운 자리다.
///
/// ## 왜 abstract class 인가 — 빠진 키를 시험이 아니라 **컴파일러**가 잡게
///
/// 문구를 `Map<String, String>` 으로 두면 키 하나를 빠뜨려도 빌드가 통과하고, 그 화면을
/// 실제로 열어 본 사람이 처음 발견한다. getter 로 두면 `class Ko implements Strings` 가
/// **하나라도 빠진 순간 컴파일되지 않는다.** 데스크탑의 `i18n/types.ts` 가 하는 일과 같고,
/// 여기서는 그것이 타입이 아니라 상속으로 선다.
///
/// ## `en` 이 원본이다
///
/// 저장소 관례다 — 주석은 한국어, UI 문자열은 영어([en.dart] 가 원본). 뒤집으면 같은 문구가
/// 저장소 안에서 두 언어를 원본으로 갖는다.
///
/// ## 새 문구를 더할 때
///
/// 1. 여기에 getter 를 더한다.
/// 2. `en.dart` 와 `ko.dart` **둘 다** 채운다 — 컴파일러가 강제한다.
/// 3. 값이 비어 있지 않은지는 `test/i18n_test.dart` 가 본다. 빈 문자열은 컴파일을 통과한다.
abstract class Strings {
  /// 이 묶음의 언어 코드(`en`·`ko`). 시험과 언어 전환이 읽는다.
  String get localeCode;

  /// 앱 이름. **번역하지 않는다** — 고유명사다([i18nAllowSameAsEnglish] 참고).
  String get appName;

  // ── AI 사용량(designer 시안 v6 ⑦ 문구 표) ──────────────────────────────
  String get usageTitle;
  String usageSubtitle(int n, int m);
  String get usageSubtitleLoading;
  String get usageSubtitleNotice;
  String usageReadAt(String time);
  String get usageRefresh;
  String get usageRefreshing;
  String usageProgress(int done, int total);
  String usageDeviceReading(String device);
  String usageSomeUpdated(int done, int total);
  String get usageNoneUpdated;
  String usageBandAccounts(int n);
  String usageBandAll(String device);
  String usageBandFailed(String device);
  String usageBandNoResponse(String device);
  String usageBandFrom(String device, String time);
  String get usageReread;

  /// [time] 은 보이는 값을 읽은 때. 줄이 이미 그 시각을 적었으면 비운다.
  String usageNotUpdated(String? time);
  String usageOutdated(String device);
  String usageFileOff(String device);
  String get usagePressNoneOnline;
  String get usagePressNoneReadable;
  String get usagePressJustRead;
  String get usagePressSoon;
  String get usagePressFailed;
  String get usageStatusAvailable;
  String get usageStatusNear;
  String get usageStatusFull;
  String get usageStatusSignedOut;
  String get usageStatusStale;
  String get usageStatusUnknown;
  String get usageUploadOff;
  String usageUntil(String time);
  String usagePoolAvailable(int m, int n);
  String usageDeviceOffline(String device);
  String usageOfflineBand(String device, String time);
  String usageOnlyOn(String device);
  String usageSameAs(String pool);
  String usageDeviceOff(String device);
  String get usageLimitSession;
  String get usageLimitWeekly;
  String usageLimitModel(String model);
  String get usageReset;
  String get usageResetWaiting;
  String usageResetsAt(String time);
  String get usageResetUnknown;
  String usageSignInAgain(String device);
  String get usageNoReading;
  String usageUpdateDevice(String device);
  String usageUploadsOnReconnect(String device);
  String usageReadFailed(String reason);
  String usageLastReadFailed(String reason);
  String usageReadBy(String list);
  String usageAccountCount(int n);
  String get usageTurnOnHint;
  String get usageUnnamed;
  String usageYesterday(String time);
  String usageExpand(String name);
  String usageCollapse(String name);
  String get usageEmpty;
  String get usageEmptyHint;
  String get usageLoadFailed;
  String get usageUnsupported;
  String get usageFailSignedOut;
  String get usageFailRateLimited;
  String get usageFailTimeout;
  String get usageFailNetwork;
  String get usageFailUnsupported;
  String get usageFailOther;
  String get usageNoticeTitle;
  String get usageNoticeLead;
  String get usageNoticeWhat;
  String get usageNoticeWhatBody;
  String get usageNoticeWho;
  String get usageNoticeWhoBody;
  String get usageNoticeDevices;
  String get usageNoticeDevicesBody;
  String usageNoticeDevicesOn(String devices);
  String usageNoticeDevicesOff(String devices);
  String get usageNoticeOff;
  String get usageNoticeOffBody;
  String get usageNoticeOffWhere;
  String get usageNoticeConfirm;
  String get usageNoticeSaving;
  String usageNoticeFailed(String reason);
  String get usageNoticeFailNetwork;
  String get usageNoticeFailServer;
  String get usageNoticeDone;

  // ── API 키 사용량 ──
  String get keyUsageTitle;
  String get keyUsageSeparate;
  String get keyUsageScope;
  String get keyUsageRetention;
  String get keyUsagePeriod;
  String get keyUsageDaysToday;
  String get keyUsageDaysWeek;
  String get keyUsageDaysMonth;
  String keyUsageSinceToday(String date);
  String keyUsageRange(String date);
  String keyUsageFirstRecord(String date);
  String get keyUsageInput;
  String get keyUsageOutput;
  String get keyUsageCacheRead;
  String get keyUsageCacheWrite;
  String get keyUsageInputHint;
  String keyUsageTokens(String n);
  String keyUsageTurns(int count);
  String get keyUsageLastUsed;
  String keyUsageToday(String time);
  String keyUsageMoreModels(int n);
  String get keyUsageNone;
  String keyUsageMissed(int count);
  String get keyUsageMissedNote;
  String keyUsageOnlyMissed(int count);
  String get keyUsageOnlyMissedNote;
  String get keyUsageUnknownModel;
  String get keyUsageDeleted;
  String keyUsageDeletedTitle(String date);
  String keyUsageDeletedTitleTime(String date, String time);
  String keyUsageTopModel(String model, int n);
  String get keyUsageDeletedNote;
  String keyUsageMoreDeleted(int count);
  String get keyUsageLoading;
  String get keyUsageLoadFailed;
  String get keyUsageTag;
  String keyUsageTitleProvider(String provider);
  String keyUsageTitleHost(String host);
  String keyUsageUsedBy(String names);

  // ── 연결 화면 ────────────────────────────────────────────────────────
  /// 서버 주소를 받는 화면의 제목.
  String get connectTitle;

  /// 주소 입력칸의 라벨.
  String get connectServerUrlLabel;

  /// 주소 입력칸이 비었을 때 자리에 뜨는 예시.
  String get connectServerUrlHint;

  /// 다음으로 넘어가는 버튼.
  String get connectContinue;

  /// 주소를 아예 안 적었다.
  String get connectErrorEmpty;

  /// 주소의 모양이 아니다(예: 공백, 스킴 없음).
  String get connectErrorMalformed;

  /// **평문 `http://` 주소를 막는다.** 계획서 §4 — iOS 의 ATS 는 평문 연결을 차단하면서
  /// 사유 없는 "연결 실패" 만 돌려준다. 그래서 앱이 저장하기 **전에** 먼저 말한다.
  String get connectErrorInsecure;

  // ── 공통 ─────────────────────────────────────────────────────────────
  /// 무언가를 기다리는 동안.
  String get commonLoading;

  /// 되돌아가기.
  String get commonBack;

  /// 다시 해 보기.
  String get commonRetry;

  // ── 소유자 확인 카드(비밀·외부 API) ──
  String ownerAskTitleSecret(String agent, String owner);
  String ownerAskTitleApi(String agent);
  String ownerAskOwnerTitleSecret(String agent);
  String ownerAskOwnerTitleApi(String agent);
  String ownerAskCaption(String owner);
  String ownerAskWaiting(String owner);
  String get ownerAskAskedBy;
  String get ownerAskSecret;
  String get ownerAskConnection;
  String get ownerAskAddress;
  String get ownerAskLimit;
  String get ownerAskLimitOnce;
  String get ownerAskPrivateSecret;
  String get ownerAskPrivateApi;
  String get ownerAskLockedSecret;
  String get ownerAskLockedApi;
  String get ownerAskLoadFailedSecret;
  String get ownerAskLoadFailedApi;
  String get ownerAskWhyServer;
  String ownerAskWhyUnknown(String code);
  String get ownerAskChangedHands;
  String get ownerAskContentChanged;
  String ownerAskSendFailed(String why);
  String get ownerAskWarnSecret;
  String ownerAskHidden(int count);
  String get ownerAskUnnamed;
  String get ownerAskAllow;
  String get ownerAskDeny;
  String ownerAskAllowed(String who, String time, String until);
  String ownerAskAllowedUsed(String who, String time);
  String ownerAskUsedSecret(String time);
  String ownerAskUsedApi(String time);
  String ownerAskDeniedSecret(String who, String time);
  String ownerAskDeniedApi(String who, String time);
  String get ownerAskExpired;
  String get ownerAskRanOut;

  // ── 설정 변경 승인 카드 ──
  String settingAskTitle(String agent);
  String settingAskTitleDelete(String agent, String name);
  String settingAskCaption(String owner);
  String settingAskWaiting(String owner);
  String get settingAskChangedHands;
  String get settingAskLoading;
  String get settingAskLoadFailed;
  String get settingAskLocked;
  String get settingAskWhyLabel;
  String get settingAskWhyDelete;
  String get settingAskWhySelfChange;
  String get settingAskWhyOtherDelegate;
  String get settingAskWhyPoolCrosses;
  String get settingAskWhyModelCrosses;
  String get settingAskWhyAdminAgent;
  String get settingAskWhyNotAsked;
  String get settingAskWhyOthersSpoke;
  String get settingAskActionAgentCreated;
  String get settingAskActionAgentUpdated;
  String get settingAskActionAgentDeleted;
  String get settingAskFieldHandle;
  String get settingAskFieldDisplayName;
  String get settingAskFieldInstructions;
  String get settingAskFieldModel;
  String get settingAskEmpty;
  String get settingAskTo;
  String get settingAskWithheld;
  String get settingAskUnknownChannel;
  String settingAskSameLines(int count);
  String settingAskDiffCount(int total, int added, int removed);
  String settingAskDiffNew(int added);
  String get settingAskIrreversible;
  String get settingAskLossMemories;
  String get settingAskLossTokens;
  String get settingAskLossSecretGrants;
  String get settingAskLossReservations;
  String get settingAskLossAutomations;
  String settingAskCount(int count);
  String get settingAskUnknown;
  String settingAskOthersAutomations(int count);
  String get settingAskAutomationNote;
  String get settingAskDeleteNote;
  String settingAskPauses(int count);
  String get settingAskApprove;
  String get settingAskApproveDelete;
  String get settingAskDeny;
  String get settingAskSending;
  String get settingAskContentChanged;
  String settingAskSendFailed(String why);
  String settingAskSendUnsure(String why);
  String get settingAskFailOffline;
  String get settingAskFailServer;
  String get settingAskFailOff;
  String settingAskFailUnknown(String code);
  String settingAskApproved(String who, String time);
  String settingAskApprovedDelete(String who, String time);
  String settingAskDenied(String who, String time);
  String get settingAskExpired;
  String get settingAskClosedChanged;
  String get settingAskClosedRevoked;
  String get settingAskFieldChannels;
  String get settingAskFieldPool;
  String settingAskTitleDeleteAutomation(String agent, String name);
  String get settingAskActionAutomationCreated;
  String get settingAskActionAutomationUpdated;
  String get settingAskActionAutomationDeleted;
  String get settingAskFieldName;
  String get settingAskFieldBody;
  String get settingAskFieldTrigger;
  String get settingAskFieldChannelId;
  String get settingAskFieldDebounceSec;
  String get settingAskFieldEnabled;
  String get settingAskOn;
  String get settingAskOff;
  String get settingAskSpeaksAsMe;
  String get settingAskAutomationDeleteNote;
  String settingAskTitleDeleteSkill(String agent, String name);
  String get settingAskWhySkillTools;
  String get settingAskWhySkillFlagged;
  String get settingAskActionSkillCreated;
  String get settingAskActionSkillUpdated;
  String get settingAskActionSkillDeleted;
  String get settingAskFieldSkillBody;
  String get settingAskConfirmsSkill;
  String get settingAskSkillDeleteNote;
  /// 자동화 시작 조건 — 데스크톱 `automations.trigger.*` 와 같은 문장이다.
  String automationTriggerDaily(String at);
  String automationTriggerWeekly(String days, String at);
  String automationTriggerMonthly(int day, String at);
  String get automationTriggerWebhook;
  String automationTriggerFailure(int count);
  String get automationEventPush;
  String get automationEventPrMerged;
  String get automationEventRelease;
  String get automationEventWorkflow;
  String get automationChangeAdded;
  String get automationChangeModified;
  String get automationChangeRemoved;
  String timeZoneOf(String city);
  /// 일요일부터 — 서버의 요일 번호(0=일)가 자리다.
  List<String> get automationWeekdays;
  /// 화면 언어의 이름이 있는 도시. 데스크톱 `timeZoneName.ts` 의 목록과 같다.
  Map<String, String> get timeZoneCities;
  String get settingAskNow;
  String get settingAskNext;
  String get settingAskSideCompany;
  String get settingAskSidePersonal;
  String get settingAskSideNone;
  String get settingAskSideUnknown;
  String get settingAskAnyDevice;
  String settingAskDeviceLogin(String name);
  String settingAskTier(int n);
  String get settingAskActionChannelMemberAdded;
  String get settingAskActionChannelMemberRemoved;

  // ── P2 ───────────────────────────────────────────────────────────────
  /// 파일 고르기 버튼의 접근성 이름.
  String get attachmentAdd;

  /// 리액션 줄 끝의 「이모지 달기」 칩의 접근성 이름.
  String get reactionAdd;

  /// 같은 시트: 스레드를 열고 작성칸에 키보드를 올린다(채널의 최상위 글만).
  String get messageReplyInThread;

  /// 메시지를 길게 눌러 여는 시트: `harkroom://message/<id>` 링크 복사.
  String get messageCopyLink;

  /// 같은 시트: 본문(마크다운 원문, 첨부·리액션 제외) 복사.
  String get messageCopyBody;

  /// 링크를 담았다는 짧은 확인.
  String get messageLinkCopied;

  /// 본문을 담았다는 짧은 확인.
  String get messageBodyCopied;

  /// 클립보드에 못 담았다. 조용히 지나가면 사람은 붙여넣고서야 안다.
  String get messageCopyFailed;

  /// 코드 블록 머리의 복사 버튼(데스크톱 `message.code.copy` 와 같은 말).
  String get codeCopy;

  /// 복사 버튼이 잠깐 바뀌는 말(데스크톱 `message.code.copied`).
  String get codeCopied;

  /// 코드 블록을 담았다는 짧은 확인.
  String get codeCopiedToast;

  /// 시트(남의 글): 이 메시지부터 안 읽은 것으로 되돌린다.
  String get messageMarkUnread;

  /// 안 읽음으로 표시했다는 짧은 확인.
  String get messageMarkedUnread;

  // 스레드 상태 칸 길게 누르기 문장(상태 · 누구 · 이유) — 데스크톱 threadStatus.label.* 와 같은 낱말.
  String get threadStatusReceived;
  String get threadStatusRunning;
  String get threadStatusWaiting;
  String get threadStatusMyTurn;
  String get threadStatusStuck;
  String get threadStatusDone;
  String get threadStatusStopped;
  String get threadStatusSomeone;

  /// 시트(내 스레드 답글): 채널에도 올린다.
  String get messagePostToChannel;

  /// 채널에도 올렸다는 짧은 확인.
  String get messagePostedToChannel;

  /// 채널에서 거뒀다는 짧은 확인.
  String get messageRecalledFromChannel;

  /// 시트(채널에도 올린 답글): 채널에서만 거둔다. 글은 스레드에 남는다.
  String get messageRecallFromChannel;

  /// 시트(내 글): 본문 수정.
  String get messageEdit;

  /// 수정창의 저장 단추.
  String get messageEditSave;

  /// 수정창·삭제 확인창의 취소 단추.
  String get messageEditCancel;

  /// 시트(내 글·admin): 삭제. 빨강, 구분선 아래.
  String get messageDelete;

  /// 삭제 확인창 제목.
  String get messageDeleteConfirmTitle;

  /// 삭제 확인창 본문. 되돌릴 수 없다는 것을 말한다.
  String get messageDeleteConfirmBody;

  /// 삭제 확인창의 지우기 단추.
  String get messageDeleteConfirm;

  /// 수정·삭제·올리기·거두기·안 읽음 실패. 조용히 지나가지 않는다.
  String get messageActionFailed;

  /// 작성칸 왼쪽 @ 버튼(개정판 3.4)의 접근성 이름. 누르면 칸에 `@` 를 넣어 후보 줄을 연다.
  String get mentionAdd;

  /// 올리기 실패. **조용히 지나가지 않는다** — 칩이 사라진 이유를 사람이 알아야 한다.
  String get attachmentUploadFailed;

  /// 작성칸 그림의 전체 화면 보기 아래 버튼 — 붙인 것을 뗀다(보낸 것을 지우는 것이 아니다).
  String get attachmentRemove;

  /// 작성칸 첨부의 × 의 접근성 이름.
  String attachmentRemoveNamed(String name);

  /// 첨부 시트: 사진 보관함(PHPicker — 권한을 묻지 않는다).
  String get attachLibrary;

  /// 첨부 시트: 카메라로 사진 찍기.
  String get attachCamera;

  /// 첨부 시트: 파일 앱에서 고르기.
  String get attachFile;

  /// 카메라 줄이 비활성일 때의 보조 문구(시뮬레이터).
  String get attachCameraUnavailable;

  /// 카메라 권한이 꺼진 상태: 시트 제목·본문·버튼.
  String get cameraDeniedTitle;
  String get cameraDeniedBody;
  String get cameraDeniedClose;
  String get cameraDeniedOpenSettings;

  /// 권한 말고 다른 이유로 카메라가 안 열렸다.
  String get cameraOpenFailed;

  /// 링크 확인 시트의 머리.
  String get linkConfirmTitle;

  /// `harkroom://message/<id>` 를 눌렀는데 그 메시지가 없다(404 — 지워졌거나 다른 커뮤니티의 링크).
  String get messageLinkGone;

  /// 그 메시지가 내가 못 보는 대화에 있다(403).
  String get messageLinkForbidden;

  /// 그 밖의 실패(연결 등).
  String get messageLinkFailed;

  /// 본문 속 글 링크 칩 — 볼 수 없는 글(작성자·채널·시각을 싣지 않는다).
  String get msgRefLocked;
  /// 글 링크 칩 — 지워진 글.
  String get msgRefDeleted;
  /// 글 링크 칩 — 이 서버에 없는 글(깨진 링크).
  String get msgRefMissing;
  /// 글 링크 칩 — 미리보기를 못 받았다.
  String get msgRefFailed;
  /// 첨부 칩 — 첨부 요약을 못 받았다.
  String get attRefFailed;
  /// 글 링크 칩 — 지금 보는 스레드 안의 글.
  String get msgRefAbove;
  /// 글 링크 칩의 화면 읽기 라벨. `{author}`·`{excerpt}` 자리.
  String get msgRefSemantics;

  /// 시트 주 버튼 — 그 글로 간다.
  String get msgRefOpen;

  /// 시트 — 그 글이 든 스레드를 연다.
  String get msgRefOpenThread;

  /// 시트 — 글 링크를 복사.
  String get msgRefCopyLink;

  /// 시트 머리 — 작성자가 에이전트.
  String get msgRefAgent;

  /// 시트 머리 — 작성자가 사람.
  String get msgRefPerson;

  /// 시트·카드 경로 「# 채널 › 스레드」.
  String get msgRefThread;

  /// 시트·카드 — 그 글의 첨부 수.
  String get msgRefAttachments;

  /// 🔒 시트 머리 아래 줄.
  String get msgRefLockedSub;

  /// 🔒 시트 안내.
  String get msgRefLockedBody;

  /// 🗑 시트 머리 아래 줄.
  String get msgRefDeletedSub;

  /// ⛓ 시트 머리 아래 줄.
  String get msgRefMissingSub;

  /// 불러오지 못함 시트 머리 아래 줄.
  String get msgRefFailedSub;

  /// 칩 접근성 힌트(시안 규칙 10).
  String get msgRefHint;

  /// 링크 확인: 열기.
  String get linkConfirmOpen;

  /// 링크 확인: 취소.
  String get linkConfirmCancel;

  /// 표가 행 상한에서 잘렸을 때 남는 줄. `{n}` 은 숨긴 행 수.
  String get markdownTableMoreRows;

  /// userinfo 가 붙은 주소 경고.
  String get linkUserInfoWarning;

  /// 호스트에 비ASCII 글자 경고.
  String get linkNonAsciiWarning;

  /// 못 읽음: 서버가 실패로 답했다.
  String get loadFailedServer;

  /// 못 읽음: 볼 권한이 없다.
  String get loadFailedForbidden;
  /// 날짜 줄: 오늘.
  String get dayToday;

  /// 날짜 줄: 어제.
  String get dayYesterday;

  /// 날짜 줄: 그 밖의 날. {m}·{d} 가 월·일.
  String get dayDate;

  /// 멘션 거절 줄(데스크탑 message.mentionDenied 와 같은 말). {handles} 가 @이름들.
  String get mentionDeniedLine;

  /// 읽지 못한 것.
  String get loadFailedHint;

  /// 채널 메시지를 못 읽음.
  String get messagesLoadFailed;

  /// 스레드 답글을 못 읽음.
  String get threadLoadFailed;

  /// 스레드의 원글을 끝내 못 찾았다(지워졌거나 채널·스레드 응답 둘 다에 없다). 회색 한 줄로 그 자리에 선다.
  String get threadRootMissing;

  /// 링크·찾기로 옛 답글의 창을 받았는데 최신 답글이 빠져 있다 — 창 아래 띠. 누르면 최신 페이지로 간다.
  String get threadLatestReplies;

  /// 「최신 답글로 ↓」를 눌렀는데 못 받았다 — 같은 줄에 「다시 시도」와 함께.
  String get threadLatestLoadFailed;

  /// 띠가 선 동안 소켓으로 온 새 답글이 있을 때의 띠 문구 **전체**(수 앞, 행동·화살표 끝). `{n}` 은 99 넘으면 「99+」.
  /// 두 문구를 이어 붙이지 않는다 — 언어마다 순서가 다르다.
  String get threadLatestNewReplies;

  /// 스레드를 위로 굴렸을 때 작성칸 위 오른쪽에 뜨는 「↓ 최신 답글」 알약의 대기 문구(화살표는 아이콘이 맡는다).
  String get threadJumpLatest;

  /// 위로 굴린 동안 새 답글이 왔을 때의 알약 문구. `{n}` 은 99 넘으면 「99+」.
  String get threadJumpNew;

  /// 알약의 읽기 도구 이름(새 답글 없음).
  String get threadJumpA11y;

  /// 알약의 읽기 도구 이름(새 답글 n개). `{n}` 은 [threadJumpNew] 와 같다.
  String get threadJumpA11yNew;

  /// 채널을 위로 굴렸을 때 작성칸 위 오른쪽에 뜨는 「↓ 최신 메시지」 알약의 대기 문구. 스레드 알약([threadJumpLatest])의 채널판.
  String get channelJumpLatest;

  /// 위로 굴린 동안 새 메시지가 왔을 때의 알약 문구. `{n}` 은 99 넘으면 「99+」.
  String get channelJumpNew;

  /// 알약의 읽기 도구 이름(새 메시지 없음).
  String get channelJumpA11y;

  /// 알약의 읽기 도구 이름(새 메시지 n개). `{n}` 은 [channelJumpNew] 와 같다.
  String get channelJumpA11yNew;

  /// 위로 올라가 있는 동안 온 줄의 시작을 표시하는 구분선 글자(채널).
  String get channelNewDivider;

  /// 같은 구분선의 글자(스레드).
  String get threadNewDivider;

  /// 빈 채널에서 할 일.
  String get messagesEmptyHint;

  /// 채널 맨 위 — 더 오래된 말이 없다. `{name}` 은 채널 이름.
  String get channelStartLine;

  /// 채널 맨 위 — 이전 페이지를 못 받았다. 옆에 "다시 시도" 가 붙는다.
  String get olderLoadFailed;

  /// 부팅 때 서버에 못 닿음.
  String get bootUnreachableTitle;

  /// 끊김 띠.
  String get connectionLostBand;

  /// 끊김 띠의 지금 다시 붙기.
  String get connectionRetryNow;

  /// 자격증명이 죽었을 때.
  String get connectionSignInAgain;

  /// 보내기 실패 줄의 머리.
  String get sendFailed;

  /// 다시 보내는 중.
  String get sending;

  /// 못 보낸 말을 다시 보내기.
  String get resend;

  /// 못 보낸 말을 버리기.
  String get discard;

  /// 첨부가 올라가는 동안 잠긴 보내기.
  String get sendWaitsForUpload;

  /// 권한 카드(W4 위임장).
  /// H4: 권한 카드 경고(서버 경고 코드) — 굵은 머리와 까닭.
  String permWarnHead(String code);
  String permWarnWhy(String code);
  String get permMandateChip;

  /// 권한 카드(W4 위임장).
  String permMandateStarted(String date);

  /// 권한 카드(W4 위임장).
  String get permAskAddLine;

  /// 단추가 셋인 명령 카드의 머리와 [이번 실행만 허락].
  String get permAskCommand;
  String get permApproveThisRun;

  /// 권한 카드(W4 위임장).
  String get permAskNewMandate;
  String permAskOwnerTurn(String owner);

  /// 권한 카드(W4 위임장).
  String get permApproveMandate;

  /// 권한 카드(W4 위임장).
  String get permApproveNewMandate;

  /// 권한 카드(W4 위임장).
  String get permApproveOnce;

  /// 권한 카드(W4 위임장).
  String get permDeny;

  /// 같은 요청이 여러 스레드에서 기다릴 때 — 버튼마다 어디까지 적용되나(데스크톱 `sameRequest.*`). [button] 은 그 카드의 버튼 이름.
  String permReachAll(String button, int count);
  String permReachHere(String button, int others);
  String get permAlsoWaiting;
  String permAlsoUnnamed(int count);
  String permAlsoPlaces(int count);

  /// 권한 카드(W4 위임장).
  String get permOnceOperatorPicks;

  /// 권한 카드(W4 위임장).
  String get permStateAdded;

  /// 권한 카드(W4 위임장).
  String get permStateOnce;

  /// 권한 카드(W4 위임장).
  String permStateOnceGh(String gh);

  /// 권한 카드(W4 위임장).
  String get permStateDenied;

  /// 권한 카드(W4 위임장).
  String get permStateExpired;

  /// 권한 카드(W4 위임장).
  String get permStateSuperseded;

  /// 권한 카드(W4 위임장).
  String get permOpenNewCard;

  /// 권한 카드(W4 위임장).
  String get permStateMandateEnded;

  /// 권한 카드(W4 위임장) — r5: 끝난 줄 카드의 머리는 결과를 쓴다(누가 무엇을 했나).
  String permResultDenied(String who);

  /// 권한 카드(W4 위임장).
  String permResultAdded(String who);
  String permResultStandingUntil(String who, String date);
  String permResultStandingEnded(String who);
  String permResultTurn(String who);
  /// 단추가 셋인 명령 카드를 [이번 실행만 허락]으로 끝냈을 때 — 단추와 같은 말을 쓴다.
  String permResultThisRun(String who);
  /// 7일로 끝났는데 기한을 모를 때(원본을 못 읽은 거울) — 끝났다고 말하지 않는다.
  String permResultWeek(String who);
  String get permApproveWeek;
  String get permAskerYou;
  String get permAskerOwner;
  String get permAskerOther;
  String get permAskerUnknown;
  String get permAskerUnseen;
  String get permUnreadHead;
  String get permUnreadWhy;
  String get permFilesUncheckedHead;
  String get permFilesUncheckedWhy;
  String get permSomeFilesUncheckedHead;
  String get permSomeFilesUncheckedWhy;
  String get permChartUncheckedHead;
  String get permChartUncheckedWhy;
  String get permSomeChartUncheckedHead;
  String get permSomeChartUncheckedWhy;
  String get permWeekHead;
  String get permWeekRunsFileCode;
  String get permWeekScopeAnyone;
  String get permPlaceHead;
  String get permPlaceRepo;
  String get permPlacePath;
  String get permPlaceTop;
  String get permPlaceRepoUnknown;
  String get permPlaceBranchHead;
  String get permPlaceBranchWhy;
  String get permPlaceCodeHead;
  String get permPlaceCodeWhy;
  String get permUntilThisRun;
  String get permUntilWeek;
  String get permNoWeekHead;
  String permWeekScopeAsker(String name);
  String permNoWeekWhy(String code);
  String get permApproveTurn;
  String get permLimitTurn;
  String get permStateTurn;
  String get permStateThisRun;
  String get permStateWeek;
  String get permStateWeekEnded;
  String get permCapCommand;
  String get permCapTool;
  String get permCapMerge;
  String get permCapBypass;

  /// 권한 카드(W4 위임장).
  String permResultOnce(String who);

  /// 권한 카드(W4 위임장).
  String permResultNewAdded(String who);

  /// 권한 카드(W4 위임장).
  String get permYouCanDecide;
  String permDecideByOwner(String owner);
  String permDecideByList(String owner);
  String permDecideByChannel(String owner);
  String permDecideByCommunity(String owner);
  String permDecideBySwitchOff(String owner);
  String get permDecideByUnknown;
  String get permDecideByOwnerUnnamed;
  String get permDecideBySwitchOffUnnamed;
  String get permDecideByListUnnamed;
  String get permDecideByChannelUnnamed;
  String get permDecideByCommunityUnnamed;
  String permDecideLevel(int n);
  String permDecideOnlyOwner(String owner);
  String get permDecideOnlyOwnerUnnamed;
  String permDecideOwner(String owner);
  String permDecideNoWeek(String who);
  String get permDecideWeekOnlyHead;
  String permDecideWeekOnlyWhy(String who);
  String get permDecideNotAsker;
  String get permDecideAskerUnknown;
  String get permDecideChecking;
  String get permDecideCheckFailed;
  String get permDecideRecheck;
  String permDecideRefused(String why);
  String permDecideMoved(int n);
  String permDecideMovedNoWeek(int n);
  String get permDecideOnceLeft;
  String get permDecideEnded;
  String get permDecideChanged;
  String get permDecideNotAccepted;
  String get permDecideMaybeChanged;
  String get cardCaptionGrantOnce;
  String get cardCaptionGrantWeek;
  String get permErrForbidden;
  String get permErrMandateUnavailable;

  /// 권한 카드(W4 위임장).
  String get permViaChat;

  /// 권한 카드(W4 위임장).
  String get permMirrorNeutral;

  /// 권한 카드(W4 위임장).
  String get permOpenOriginal;
  String permMirrorTitle(String agent);
  String get permMirrorDecide;
  String get permOpenOriginalCard;

  /// 권한 카드(W4 위임장).
  String get permMirrorOf;

  /// 권한 카드(W4 위임장).
  String permLimitUses(int n);

  /// 권한 카드(W4 위임장).
  // 머지 카드의 [이 일의 스레드에 더하기].
  String get permWorkRow;
  String get permWorkApplies;
  String get permWorkUntilRow;
  String permWorkUntil(String span);
  String get permWorkAppliesMine;
  String get permWorkAppliesTheirs;
  String permWorkAgent(String agent);
  String get permWorkEveryone;
  String get permWorkAgentUnnamed;
  String get permWorkLoading;
  String get permWorkFailed;
  String get permWorkUnnamed;
  String get permWorkHidden;
  String get permWorkHiddenEnded;
  String get permWorkAdd;
  String permWorkAddUpTo(String span);
  String get permWorkClosed;
  String get permWorkNotMine;
  String get permWorkNotPending;
  String get permWorkNone;
  String get permWorkElsewhere;
  String get permWorkDenyOnly;
  String get permWorkDenyOnlyRequester;
  String get permWorkDenyOnlyClosed;
  String get permWorkHead;
  String get permStateAddedWork;
  String get permStateWorkRevoked;
  String get permWorkRemoveOnDesktop;
  String get permWorkOwnerRemoves;
  String permResultAddedWork(String who);
  String get permOldMerge;
  String get permOldMergeDenyOnly;
  String get permOldMergeRefused;
  
  String permLimitDays(int n);

  /// 권한 카드(W4 위임장).
  String permLimitHours(int n);

  /// 권한 카드(W4 위임장).
  String get permLimitCi;

  /// ask 답 실패 토스트.
  String get askFailed;

  /// CI 거절 카드(스레드 1fccc9a5)의 [이번 한 번] 버튼 — 「CI 실패 무시하고 이번 한 번 머지」.
  String get mergeOnceCiButton;

  /// 리액션 실패 토스트.
  String get reactionFailed;

  /// 1분 미만. 숫자를 쓰지 않는다 — 그 정밀도는 쓸모가 없다.
  String get timeUnderMinute;

  /// 분. `{n}` 이 수로 바뀐다.
  String get timeMinutes;

  /// 시간.
  String get timeHours;

  /// 일.
  String get timeDays;

  /// 아직 도는 중. `{duration}` 이 길이로 바뀐다.
  String get timeRunning;

  /// 끝났다.
  String get timeTook;

  /// 지난 일.
  String get timeAgo;

  /// 방금.
  String get timeJustNow;

  /// 아직 오지 않은 것.
  String get timeIn;

  /// 곧. 시각이 이미 지났을 때 — `0분 뒤` 는 틀린 말이 아니라 쓸모없는 말이다.
  String get timeSoon;

  /// 진행 줄의 머리말. 뒤에 마지막 진행 문구가 붙는다.
  String get agentWorking;

  /// 접힌 에이전트 주고받기 줄(데스크톱 `speech.exchange.*` 와 같은 말).
  String get exchangeDecided;
  String get exchangeFinished;
  String get exchangeCollapse;
  String exchangeCount(int n);
  /// 작업 로그 칸(CL-6)으로 접힌 띠의 머리 — 데스크톱 `speech.lane.workLog`.
  String laneWorkLog(int n);
  /// 접힌 띠 칩(s127) — 띠 안에 든 미리보기·머지·카드 수.
  String bandChipPreviews(int n);
  String bandChipMerges(int n);
  String bandChipCards(int n);
  /// 결과 아래 줄(s127) — 「v3 · 버전 3개」 · 「✓승인됨」.
  String resultVersions(int version, int count);
  String get resultAnswered;
  String resultAnsweredWith(String label);
  /// 긴 띠 가운데를 여는 단추(s127 ⑥).
  String bandMore(int n);
  String exchangeAttachments(int n);

  /// 접힌 줄 끝 「마지막 {time}」 — 데스크톱 `speech.exchange.last`.
  String get exchangeLast;

  /// 스레드 머리 「대화 / 전체」 스위치(CL-6b) — 데스크톱 `speech.lane.view.*`.
  String get resultsTitle;
  String get resultsOpen;
  String get resultsSearchHint;
  String get resultsFilterAll;
  String get resultsFilterArtifact;
  String get resultsFilterReport;
  String get resultsFilterPr;
  String get resultsFilterCard;
  String get resultsLabelArtifact;
  String get resultsLabelReport;
  String get resultsLabelPr;
  String get resultsLabelCard;
  String get resultsJump;
  String get resultsEmpty;
  String get resultsNoMatch;
  String get resultsLoadFailed;
  String get laneViewLabel;
  String get laneViewChat;
  String get laneViewAll;

  /// 작업 로그 한 줄 목록의 종류 칩 — 데스크톱 `speech.lane.kind.*`.
  String get laneKindDelegation;
  String get laneKindReport;
  String get laneKindProgress;
  String get laneKindWake;
  String get laneKindSystem;
  String get laneKindPost;
  String get laneKindMerge;

  /// 1시간 묶음 머리(`{hour}` 는 두 자리) · 줄 수 · 「N줄 더」 · 긴 구간 기간 `{from}–{to} ({duration})`.
  String get laneHour;
  String laneLines(int n);
  String laneMore(int n);
  String get lanePeriod;

  /// 시스템 줄의 「누가」 자리 — 줄을 일으킨 계정을 말한 사람처럼 적지 않는다.
  String get laneSystemAuthor;

  /// 옛/새 경계 줄 — 데스크톱 `speech.lane.boundary`.
  String get laneBoundary;

  // CL-9 N7 — 스레드 작업 로그 칸(일에 붙임).

  /// 대기 줄의 머리말.
  String get wakeStatusChecked;
  String get wakeStatusCheckedNoTime;
  String get wakeStatusCanceled;
  String get wakeStatusFired;
  String get wakeStatusAgain;
  String get wakeStatusPassed;

  /// 목적 확인 대기 줄(`meta.wake.loop`) — 서버가 목적을 다시 알리려고 세운 줄. 서버 사유는 에이전트에게 하는
  /// 긴 지시문이라 그리지 않고 회차·시각만 적는다(데스크톱 `chat.wake.loop.*`).
  String wakeLoopRound(int round, int max);
  String get wakeLoopAgainAt;
  String get wakeLoopAgain;
  String get wakeLoopFiredAt;
  String get wakeLoopCanceled;
  String get wakeLoopQuiet;
  String get wakeLoopChanged;
  String get wakeLoopLast;

  /// 목적 확인 멈춤 카드(`meta.loopStall`) — 서버 본문은 에이전트도 읽는 한국어 고정 문장이라 앱 언어로 바꿔 적는다
  /// (데스크톱 `ask.loopStall.*`).
  String get loopStallHead;
  String loopStallBody(String handle, int idle, int round, int max);
  String get loopStallCapHead;
  String loopStallCapBody(String handle, int max);
  String get loopStallCapContinue;
  String get loopStallPrompt;
  String get loopStallContinue;
  String get loopStallClose;
  String get loopStallCloseHint;
  String get loopStallRedirect;
  String get loopStallRedirectHint;
  String get loopStallWrapUp;
  String get loopStallWrapUpHint;

  // 기기 고르기와 기다리기 — 꺼진 기기를 기다리는 줄, 옮기기, 스레드의 기기, 7일 뒤 물음.
  String get deviceWaitHead;
  String get deviceWaitStarts;
  String get deviceWaitAsked;
  String get deviceWaitMinutes;
  String get deviceWaitHours;
  String get deviceWaitDays;
  String get deviceWaitStarted;
  String get deviceWaitMoved;
  String get deviceWaitStopped;
  String get deviceWaitEnded;
  String get deviceWaitOwnerMoves;
  String get deviceWaitFixed;
  String get deviceOnlyMe;
  String get deviceOn;
  String get deviceOff;
  String get deviceMoveElse;
  String get deviceStop;
  String get deviceMoveTitle;
  String get deviceMoveNote;
  String get deviceMoveStart;
  String get deviceNoConnection;
  String get deviceCannotUse;
  String get deviceUnknown;
  String get deviceRetry;
  String get deviceErrStarted;
  String get deviceErrOver;
  String get deviceErrOff;
  String get deviceErrFixed;
  String get deviceErrFailed;
  String get deviceMoveLine;
  String get deviceMoveLineDone;
  String get deviceMoveLineCanceled;
  String get deviceChosen;
  String get deviceNotLinked;
  String get deviceEndedLine;
  String get deviceEndedOpen;
  String get deviceWhyGone;
  String get deviceWhyAgentOff;
  String get deviceWhyRequester;
  String get deviceWhyClosed;
  String get deviceWhyCanceled;
  String get deviceWhyUnknown;
  String get deviceWhyDevices;
  String get deviceWhyStopped;
  String get deviceWhyOther;
  String get deviceCardBody;
  String get deviceCardPrompt;
  String get deviceCardKeep;
  String get deviceCardKeepHint;
  String get deviceCardRelease;
  String get deviceCardReleaseHint;
  String get deviceCardStop;
  String get deviceCardStopHint;
  String get deviceWaitShort;
  String get deviceThreadTitle;
  String get deviceThreadAgent;
  String get deviceThreadNone;
  String get deviceThreadOnly;
  String get deviceThreadOnlyOn;
  String get deviceThreadOnlyOff;
  String get deviceThreadWarn;
  String get deviceThreadLocked;
  String get deviceThreadLockedHow;
  String get deviceThreadUnset;
  /// 막힘 카드(`meta.stuckCard`) — 서버 본문은 에이전트에게 하는 말까지 든 한국어 고정 문장이라 앱 언어로 바꿔 적는다
  /// (데스크톱 `ask.stuck.*`).
  String stuckHead(String span);
  String stuckHeadAgain(String span);
  String stuckHeadEnded(String span);
  String stuckWhere(String where);
  String get stuckHidden;
  String get stuckQuota;
  String stuckQuotaUntil(String at);
  String get stuckWait;
  String get stuckWaitHint;
  String get stuckDetour;
  String get stuckDetourHint;
  String get stuckStop;
  String get stuckStopHint;
  String get stuckThread;
  String get stuckEndedResolved;
  String get stuckEndedOver;
  String get stuckResolvedLine;

  /// 조용할 때 한 줄(`meta.quietLine`, 데스크톱 `speech.quiet.*`). [who] 는 담당 이름 — 모르거나 가렸으면 null.
  String quietWorking(String? who, String span);
  String get quietHidden;
  String get quietCi;
  String quietLast(String ago, String text);
  /// 막힌 곳 한 마디. [why] 는 [stage] 가 `agent` 일 때만 읽는다.
  String stuckStage(String stage, String? why);

  /// 막힌 길이(`1시간 35분`). 둘째 칸이 0 이면 뺀다.
  String stuckSpan(int minutes);

  /// 내가 답할 사람이 아닌 카드 — 누가 고르는지.
  String askPickedBy(String name);
  String get pastRunSummary;
  String get pastRunExpand;
  String get pastRunCollapse;
  String get agentWorked;
  String get agentEnded;

  /// 완료 보고 카드 제목.
  String get reportTitle;

  /// 무엇을 확인했나.
  String get reportChecks;

  /// 바뀐 파일.
  String get reportFiles;

  /// 이 보고가 **닫지 못한 것**. 숨기면 끝난 것처럼 보인다.
  String get reportRemaining;

  /// 다음으로 할 일 후보.
  String get reportNext;

  /// 실패 카드 제목.
  String get failureTitle;

  /// 다시 해 보면 되는 실패.
  String get failureRetryable;

  /// 사람 손이 필요한 실패. `retryable` 을 모를 때도 이쪽이다 — 헛된 재시도를 권하지 않는다.
  String get failureNeedsHand;

  // ── P1 ───────────────────────────────────────────────────────────────
  /// 탭 이름 — 채널.
  String get tabChannels;

  /// 탭 이름 — 나와 연결.
  String get tabMe;

  /// 머리 프로필 사진 버튼의 이름(tooltip·스크린리더) — 나 시트를 연다.
  String get meSettings;

  /// 탭바: 홈 · DM · 에이전트. 「나」 는 탭이 아니라 머리의 프로필 사진이다.
  String get tabHome;
  String get tabDms;
  String get tabAgents;


  /// 에이전트 탭(S7) 묶음: 지금 도는 턴.
  String get agentsRunning;

  /// 그 묶음 머리에 붙는 수: 에이전트 수 · 건수 · 스레드 수.
  String agentsRunningCount(int agents, int turns, int threads);

  /// 에이전트 탭의 화면 읽기 이름 — 돌고 있는 일의 수를 함께 말한다(에이전트 수가 아니다).
  String tabAgentsWorking(int count);

  /// 수를 못 읽었거나 끊겼을 때의 화면 읽기 이름.
  String get tabAgentsUnknown;

  /// 에이전트 탭 묶음: 스스로 걸어 둔 다음 깨움.
  String get agentsWaiting;

  /// 그 묶음 머리 — 받아 둔 예약의 수를 함께 적는다.
  String agentsWaitingCount(int count);

  /// 예약이 1분 안일 때.
  String get agentsWakeSoon;

  /// 돌기 시작한 지 1분이 안 됐을 때 — 줄 끝의 좁은 칸이라 짧게 적는다.
  String get agentsUnderMinute;

  /// 스레드 제목 자리: 읽는 중 · 못 읽음 · 읽었지만 제목이 될 글이 없음 · 스레드를 모르는 일.
  String get agentsTitleLoading;
  String get agentsTitleMissing;
  String get agentsTitleNone;
  String get agentsNoThread;

  /// 에이전트 탭 묶음: 이 커뮤니티의 에이전트 전부.
  String get agentsAll;

  /// 도는 턴이 없을 때.
  String get agentsNoneRunning;

  /// 묶음 하나를 못 읽었거나 끊겼을 때 — 「없다」와 가른다. 무엇을 못 읽었는지는 묶음 머리가 말한다.
  String get agentsLoadFailed;

  /// 한 번 읽은 묶음을 다시 읽지 못했을 때 머리 옆에 — 아래 줄은 앞에 읽은 것이다.
  String get agentsStale;

  /// 이 스레드에서 시작해 다른 스레드에서 도는 일과 기다리는 것(`ElsewhereWorkLines`). 데스크톱 `elsewhere.*` 와 같은 말.
  String get elsewhereWorking;
  String get elsewhereBlocked;
  String get elsewhereHidden;
  String elsewhereOpenAria(String name);
  String elsewhereMore(String n);
  String get elsewhereLess;
  /// 채널 목록의 상태 칸 문장 — 다른 스레드에 남은 일(데스크톱 `elsewhere.stuck`·`elsewhere.waiting`).
  String get elsewhereStuck;
  String get elsewhereWaiting;
  String get elsewhereWaitAgent;
  String get elsewhereWaitChecks;
  String get elsewhereWaitChecksFailed;
  String get elsewhereWaitQueue;
  String get elsewhereWaitMerge;
  String get elsewhereWaitDeploy;
  String get elsewhereWaitDeployUnknown;
  String get elsewhereWaitRelease;
  String get elsewhereWaitReleaseUnknown;
  String get elsewhereBlockSilent;
  String get elsewhereBlockFailed;
  String get elsewhereBlockQuota;
  String get elsewhereBlockChecks;
  String get elsewhereBlockConflict;
  String get elsewhereBlockQueue;
  String get elsewhereBlockReview;
  String get elsewhereBlockMerge;
  String get elsewhereBlockUnknown;

  /// 「내가 시킨 일」 줄(`RequestedTurns`)과 에이전트 탭의 「내가 시킴」.
  String get requestedTag;
  String get requestedMine;
  String get requestedWorking;
  String get requestedMixed;
  String get requestedStop;
  String get requestedKeep;
  String get requestedConfirmMine;
  String get requestedConfirmOthers;
  String get requestedStopping;
  String get requestedLate;
  String get requestedStopAgain;
  String get requestedStopped;
  String get requestedEnded;
  String get requestedOffline;
  String get requestedOutdated;
  String get requestedDenied;
  String get requestedUnsent;
  String get requestedRetry;
  String requestedMinutes(String n);
  String requestedMore(String n);
  String requestedConfirmTitle(String name);

  /// DM 탭이 빌 때.
  String get dmsEmpty;

  /// 홈 묶음 머리(S5b): 즐겨찾기 · (사용자 섹션은 이름 그대로) · 채널.
  String get sectionStarred;
  String get sectionChannels;

  /// 섹션 옮기기 시트·섹션 머리(S4, 서버 섹션 표).
  String sectionMoveTitle(String channel);
  String get sectionNew;
  String get sectionRemove;
  String get sectionNameHint;
  String get sectionCreate;
  String get sectionCancel;
  String get sectionMoveFailed;
  String get sectionNameTaken;
  /// 옮긴 뒤 스낵바(designer s2) — 「#채널 → 섹션」. 빼기면 section 자리에 [sectionChannels].
  String sectionMoved(String channel, String section);
  /// 별표 채널의 시트 안내(designer n4) — 별표면 FAVORITES 에만 보인다.
  String get sectionStarredNote;
  String get sectionHasUnread;
  String get sectionEmpty;

  /// 바로가기 카드(S5c): 안 읽은 말이 있는 채널.
  String get cardNew;

  /// 바로가기 카드: 담아 둔 것 중 할 것 개수(#219).
  String get cardSaved;

  /// 메시지 시트: 나중에 볼 목록에 담기(데스크톱 message.save 와 같은 말).
  String get messageSave;

  /// 메시지 시트: 담은 것을 목록에서 빼기.
  String get messageUnsave;

  /// 담긴 글의 이름줄 끝 표식(데스크톱 message.savedMark) — 짧은 말.
  String get messageSavedMark;

  /// 그 표식의 긴 말(스크린리더, 데스크톱 message.savedMarkTooltip).
  String get messageSavedMarkLong;

  /// 담은 뒤 토스트.
  String get savedAdded;

  /// 담은 뒤 토스트의 버튼 — 저장 화면으로 간다.
  String get savedOpenList;

  /// 뺀 뒤 토스트.
  String get savedRemoved;

  /// 저장 토스트의 되돌리기 버튼.
  String get savedUndo;

  /// 담기 실패(403·404 — 다시 해도 같다).
  String get savedSaveFailed;

  /// 빼기·완료 표시 실패.
  String get savedActionFailed;

  /// 저장 화면 제목.
  String get savedTitle;

  /// 저장 화면 칸: 할 것.
  String get savedTabOpen;

  /// 저장 화면 칸: 완료.
  String get savedTabDone;

  /// 할 것 칸이 비었다.
  String get savedEmptyOpen;

  /// 할 것 칸이 비었을 때 담는 법.
  String get savedEmptyOpenHint;

  /// 완료 칸이 비었다 — 담는 법은 말하지 않는다.
  String get savedEmptyDone;

  /// 저장 목록을 못 읽었다.
  String get savedLoadFailed;

  /// 줄의 ✓ 버튼(접근 이름).
  String get savedMarkDone;

  /// 완료 칸 줄의 ↺ 버튼(접근 이름).
  String get savedMarkOpen;

  /// 완료로 옮긴 뒤 토스트.
  String get savedMovedDone;

  /// 할 것으로 되돌린 뒤 토스트.
  String get savedMovedOpen;

  /// 지운 글의 자리.
  String get savedDeleted;

  /// 볼 수 없는 채널의 글 자리.
  String get savedUnavailable;

  /// DM 탭 머리 ＋·사람 고르기 화면 제목(하단 네비 D8).
  String get newDm;

  /// DM 이 없을 때 빈 화면의 버튼.
  String get newDmStart;

  /// 사람 고르기 화면의 거르기 칸.
  String get newDmFilter;

  /// 거르기에 맞는 사람이 없다.
  String get newDmNoMatch;

  // ── 채널 만들기·정보(새 채널 화면·채널 정보 화면) ──
  String get chNew;
  String get chCreate;
  String get chNameLabel;
  String get chNameRule;
  String get chNameTaken;
  String get chNameBadChars;
  String get chNameTooLong;
  String get chVisibilityDesktopOnly;
  String get chVisibility;
  String get chPublic;
  String get chPrivate;
  String get chPrivateHint;
  String get chPublicHint;
  String get chTopicOptional;
  String get chTopic;
  String get chInitialMembers;
  String get chAddMember;
  String chRemoveChip(String name);
  String get chCreateFailed;
  String chMembersPartial(String n);
  String get chPickPeople;
  String get chPickAgents;
  String chPickDone(String n);
  String get chPickFilter;
  String get chPickNoMatch;
  String get chInfo;
  String get chEdit;
  String get chSave;
  String get chEditTitle;
  String get chNoTopic;
  String get chArchived;
  String get chRepo;
  String chMembersCount(String n);
  String get chMembersLoadFailed;
  String get chRetry;
  String get chArchive;
  String get chUnarchive;
  String get chArchiveConfirm;
  String get chUnarchiveConfirm;
  String get chLeave;
  String get chLeaveConfirm;
  String get chLeaveLast;
  String get chLeaveAnyway;
  String get chCancel;
  String get chRemoveMember;
  String chRemoveMemberConfirm(String name);
  String get chActionFailed;
  String get chGone;
  String get chAgentBadge;

  // ── 스레드 계획판 ────────────────────────────────────────────────────
  /// 칩. 「Plan 3/7」.
  String planChip(int done, int total);

  /// 칩에 붙는 막힘 글자. 폰에는 마우스를 올려 보는 설명이 없다(시안 v3).
  String planChipBlocked(int n);

  /// 칩의 VoiceOver. 「Plan 13 of 27 steps done」.
  String planChipSemantics(int done, int total);

  /// 칩 VoiceOver 의 막힘.
  String planBlockedSemantics(int n);



  /// 띠의 VoiceOver 힌트.
  String get planOpenHint;
  String get planTitle;
  String get planNext;
  String get planBlocked;
  String get planWaitingOn;
  String get planReady;
  String get planReadyAfter;
  String get planOpenLinked;
  String get planLinkedHidden;
  String get planStale;


  String get planFlagged;
  String get planLoadFailed;

  /// 시트 머리 「5분 전 고침」.
  String planEditedAgo(String ago);

  /// 머리의 「그룹 8 · 단계 40」.
  String planMetaCounts(int groups, int steps);
  String get planFlowShow;
  String get planFlowHide;
  String planSum(String kind, int n);
  String planSumCycle(int i, int n);

  /// 그룹 머리의 「· 진행 n」.
  String planGroupActive(int n);
  String get planRowDone;
  String get planRowMine;
  String get planRowPerson;
  String planRowWaiters(int n);
  String planRowPr(int number);
  String planRowMore(int n);
  String get planRowNoLink;
  String get planManagerLabel;
  String get planManagerNone;
  String get planManagerEdit;
  String get planManagerFailed;
  String get planStartButton;
  String get planStartAll;
  String get planStartGo;
  String planStartGoN(int n);
  String get planStartStarting;
  String get planStartCancel;
  String get planAskButton;
  String get planAskBar;
  String get planAskTo;
  String get planAskToNone;
  String get planAskReasonManager;
  String get planAskReasonAssignee;
  String get planAskReasonHuman;
  String get planAskReasonNone;
  String get planAskClose;
  String get planAskHint;
  String get planRefDeleted;
  String get planRefNoPlan;
  String get planRefHidden;
  String get planRefTitleChanged;
  String get planStartBodyLabel;
  String planStartBodyLabelTo(String handle);
  String planStartRowTo(String handle);
  String get planStartRefreshing;
  String planStartPartial(int n, int m);
  String get planStartPostFailed;
  String planStartNotNotified(String handles);
  String get planStartClose;
  String planStartViaManager(String handle);
  String planStartToAssignee(String handle);
  String get planStartSelf;
  String get planStartPickTitle;
  String get planStartPick;
  String get planStartLoading;
  String planStartBulkTitle(int n);
  String planStartBulkTurns(int n);
  String get planStartChanged;
  String get planStartFailed;
  String get planStartOtherHuman;
  String planStartJustStarted(String who);
  String get planStartPostLink;

  /// 시작하지 못한 사유(서버 코드 → 글). 모르는 코드는 일반 실패 글로 떨어진다.
  String planStartSkip(String code);

  /// 관리 에이전트를 못 거친 사유(서버 코드 → 글).
  String planStartManagerSkip(String code);
  String get planWhyToggle;
  String get planWhyCollapse;
  String get planWhyTitle;
  String get planWhyDep;
  String get planWhyCard;
  String get planWhyMessage;
  String get planWhyPr;
  String get planWhyWorkitem;
  String get planWhyGoto;
  String get planWhyNone;
  String planPillMine(String title, int n);
  String planPillActive(String title, int n, int done, int total);
  String planPillDone(String title);
  String planPillBlocked(String title, int done, int total);
  String planPillWaiting(String title);
  String planPillWaitingCount(String title, int done, int total);
  String planPillCount(String title, int done, int total);


  String get planStateBlocked;
  String get planStateActive;
  String get planStateDone;
  String get planStateWaiting;
  String get planStateReady;
  String get planStateHidden;

  /// 「손볼 곳」 — 서버 단계 처분 판정에서 미처분으로 남은 단계. 추정이 아니라 판정이라 물음표가 없다.
  String planSumAttn(int n);
  String planChipAttn(int n);

  /// 낭독: 「손볼 곳 3개」.
  String planAttnSemantics(int n);

  /// 꼴(`idle`·`startable`·`no_assignee`·`human_no_card`·`blocked_no_reason`·`review_due`)의 꼬리표·제목·고치는 법.
  String planDisposeTag(String shape);
  String planDisposeTitle(String shape);
  String planDisposeFix(String shape);

  /// 「다시 볼 때 지남 — {at}에 다시 보기로 했다」.
  String planDisposeReviewDueAt(String at);

  /// 있는 근거 한 줄 「… 있음」 — [key] 는 `delegation`·`turn`·`card`·`watch`·`dep`.
  String planDisposeSignal(String key);

  /// 없는 근거를 묶은 줄의 머리 「없음:」.
  String get planDisposeNone;

  /// 묶은 줄에 쓰는 짧은 이름 — 「위임」·「턴」….
  String planDisposeSignalShort(String key);

  /// 「7시간째」 — 가장 큰 단위 하나.
  String planDisposeSince(Duration quiet);
  String planDisposeJudged(String since);
  String planStallWoke(String at, String who);

  /// 「멈춤?」 관리자 깨움 시스템 줄(`meta.planStall`) — 첫 줄 사유, 단계 줄, 넘친 수, 끝줄 할 일. [who] 가 없으면 「담당 모름」.
  String planStallWakeHead(String manager, int hours);
  String planStallWakeStep(String id, String title, String? who, String since);
  String planStallWakeMore(int n);
  String get planStallWakeTail;

  /// 메시지 `ui` 그림 — 그릴 수 없을 때의 점선 한 줄, 표의 접기·빈 표.

  // ── 카드 B 틀(R5 카드 통합 B, Q3) ──────────────────────────────────────
  /// 등급 배지 ① 에이전트 버튼.
  String get cardGradeAgent;
  /// 등급 배지 ② 선택.
  String get cardGradeChoice;
  /// 등급 배지 ③🔒 서버 권한.
  String get cardGradeGrant;
  /// 서버 권한 카드의 봉인 머리(에이전트 글은 이 안에 들어가지 않는다, B9).
  String get cardSealHeader;
  /// C1 고정 캡션 — 배지 옆 muted 한 줄. ① {agent} 는 글쓴이.
  String cardCaptionAgent(String agent);
  String get cardCaptionChoice;
  /// ③ {owner} 는 같은 글 meta 의 소유자.
  String cardCaptionGrant(String owner);
  String get cardGrantApprove;
  String get cardGrantDecline;
  String get cardGrantReapprove;
  String get cardGrantSevenDays;
  String get cardGrantApproveOnce;
  /// AccountSelect — 누를 때 서버에서 계정을 받아 온다(B3).
  String get cardAccountPick;
  String get cardAccountNone;
  String get cardGrantApproveTurn;
  String get cardChoiceHint;
  String get cardMyTurn;
  String cardAnswered(String label, String time);
  String cardAnsweredBy(String label, String time, String who);
  String get cardTextSend;
  /// ② 선택 카드의 답 칸 이름 — 서버가 준 `label` 은 영어 고정이라 앱 문구를 쓴다(데스크톱 `cardUi.reply`).
  String get cardReply;
  /// 묶음 카드의 n번째 줄(1부터) — 원본 카드로 간다.
  String cardBundleRow(int n);
  /// ScopeList 칸 이름(repo·pr·head·rule·account·channel·expires).
  String cardScopeField(String field);
  /// 누름이 실패했을 때.
  String get cardPressFailed;
  /// v10 — 입력 값을 보내는 버튼 옆 한 줄(보낸 값은 채널 사람이 본다).
  String get a2uiValuesHint;
  /// v10 — 시각만 고르는 DateTimeInput 에서 min·max 밖을 골라 버렸을 때.
  String a2uiTimeOutOfRange(String min, String max);

  /// 누름이 서버에서 거절됐을 때 — 서버가 준 code 를 같이 보인다(무엇이 막았는지 사람이 알게).
  String cardPressRejected(String code);
  /// 결정 버튼 거절 까닭 한 줄(시안 v1 ③) — 데스크톱 `cardUi.grantErr.*` 와 같은 문구.
  String get cardGrantErrMandateUnavailable;
  String get cardGrantErrMandateLineFailed;
  String get cardGrantErrNotOnce;
  String cardGrantErrOther(String code);
  String get cardHintChatOnce;
  String get cardHintMandateEnded;
  String get cardHintThreadClosed;
  /// 글 「승인」으로 닫힌 권한 카드 상태 줄(시안 v1 ⑤) — 「✓ 이번 한 번 허락함 · 누구 · 글로 HH:MM」.
  String get cardGrantedOnce;
  /// 머지 권한 카드에 서버가 쓴 글(`api/merge_card_text.dart`). [mergeCardBlocked] 의 code 는 네 거절 코드뿐이다.
  String mergeCardRequest(String who);
  String mergeCardReason(String reason);
  String mergeCardFailedChecks(String names);
  String mergeCardCiTarget(String repo, String number, String head);
  String mergeCardTarget(String repo);
  /// 만료 시각 — [at] 의 시·분을 그대로 적는다(시간대는 부르는 쪽이 맞춘다).
  String mergeCardExpiry(DateTime at);
  String get mergeCardPrompt;
  String get mergeCardPromptCi;
  String mergeCardBlocked(String code, String number);
  String cardViaChat(String time);

  String get a2uiRejected;
  String get a2uiRejectedInvalid;
  /// 모르는 컴포넌트 이름 **뒤에** 붙는 말(이름은 코드 글꼴로 따로 그린다).
  String get a2uiUnknownComponentTail;
  /// v9 Modal 겹창 머리 — 누가 보낸 창인지(앱 창과 헷갈리지 않게).
  String a2uiModalFrom(String name);
  String get a2uiModalFromAgent;
  String get a2uiModalClose;
  /// Modal trigger 의 화면 읽기 힌트.
  String get a2uiModalOpenHint;
  /// 라벨 없는 ChoicePicker 가 Modal trigger 일 때 빌릴 라벨.
  String get a2uiModalOpenFallback;
  /// v9 Tabs 화면 읽기 힌트 — 「탭 i/n」.
  String a2uiTabOf(int i, int n);
  /// v9 Video·AudioPlayer — 누르기 전에는 받지 않는다.
  String get a2uiMediaVideo;
  String get a2uiMediaAudio;
  String a2uiMediaPlay(String what);
  String get a2uiMediaFailed;
  String a2uiMoreRows(int n);
  String get a2uiNoRows;
  /// 보고 그림 「할 일」 상자의 고정 머리(Text 가 `☐ ` 로 시작할 때).
  String get a2uiTodoHeading;
  /// 결과 한 줄(✅/❌/⚠️)을 읽어 줄 때 앞에 붙는 말(화면은 ✓✕! 기호만).
  String get a2uiResultOk;
  String get a2uiResultFail;
  String get a2uiResultWarn;
  /// Checklist(카탈로그 v5) — 다 ✓ 했을 때 머리 오른쪽.
  String get a2uiChecklistAllDone;
  /// 서버가 ✓ 를 받지 않을 때(옛 서버·스위치 꺼짐·404) 목록 아래 조용한 한 줄.
  String get a2uiChecklistReadOnly;
  /// 403 — 이 사람은 ✓ 할 수 없다.
  String get a2uiChecklistForbidden;
  /// 429 — 너무 잦다.
  String get a2uiChecklistRateLimited;
  /// 그 밖의 실패.
  String get a2uiChecklistFailed;
  /// ✓ 한 사람을 계정 목록에서 못 찾을 때 — id 를 그대로 보이지 않는다.
  String get a2uiChecklistUnknownUser;
  /// 어제 ✓ 한 시각(`어제 09:30`).
  String a2uiChecklistYesterday(String time);
  /// Stat trend 를 읽어 줄 때의 말(화면은 ▲▼– 만).
  String get a2uiTrendUp;
  String get a2uiTrendDown;
  String get a2uiTrendFlat;

  /// DM 을 열지 못했을 때.
  String get newMessageDmFailed;

  /// 「새로 온 것」 만 볼 때 안 읽은 채널이 없다.
  String get unreadOnlyEmpty;

  /// 어느 계정으로 들어와 있나. `{handle}` 이 바뀐다.
  String get meSignedInAs;

  /// 나 탭 — 이 기기에 로그인해 둔 커뮤니티 목록의 머리.
  String get meCommunitiesSection;

  /// 커뮤니티를 하나 더 로그인한다(데스크탑 레일과 같은 말).
  String get communityAdd;

  /// 목록에서 지금 쓰는 커뮤니티(✓ 의 읽기 이름).
  String get communityCurrent;

  /// 토큰이 죽은 커뮤니티. 지우지 않고 이 말로 남긴다.
  String get communityExpired;

  /// 전환 시트 — 나 탭의 커뮤니티 목록으로 간다.
  String get communityManage;

  /// 머리 타일의 스크린리더 이름. `{name}` 이 바뀐다.
  String get communitySwitcherLabel;

  /// 머리 타일에 점이 있을 때 이름 뒤에 붙는다(데스크탑 rail.community.tileOthers 와 같은 뜻).
  String get communityOthersWaiting;

  /// 만료된 커뮤니티 행의 부제.
  String get communityExpiredSubtitle;

  /// 이 기기의 커뮤니티 전부에서 로그아웃.
  String get communitySignOutAll;

  /// 모두 로그아웃 확인. `{count}` 가 바뀐다.
  String get communitySignOutAllConfirm;

  /// 확인 시트의 취소.
  String get communityCancel;

  /// 커뮤니티 하나에서만 로그아웃. `{name}` 이 바뀐다.
  String get communitySignOutOne;

  /// 커뮤니티 화면에서 그리로 옮긴다.
  String get communitySwitchTo;

  /// 옮긴 직후 토스트. `{name}`·`{handle}` 이 바뀐다. **이름 뒤에 조사를 붙이지 않는다** — 커뮤니티 이름은
  /// 대개 로마자라 받침을 가릴 수 없다(designer #1056).
  String get communitySwitched;

  /// 이 기기에서만 쓰는 커뮤니티 이름.
  String get communityLabel;

  /// 표시 이름 칸 설명.
  String get communityLabelHint;

  /// 커뮤니티 화면 — 로그인한 계정.
  String get communityAccount;

  /// 커뮤니티 화면 — 서버 주소.
  String get communityServer;

  /// 커뮤니티 화면 — 서버 릴리스 번호.
  String get communityVersion;

  /// 서버 버전을 못 읽었다.
  String get communityVersionUnknown;

  /// 커뮤니티 화면 — 서버가 답하는 데 걸린 시간.
  String get communityResponseTime;

  /// 응답 시간을 재는 중.
  String get communityResponseTimeMeasuring;

  /// 서버와 이어져 있는데 응답 시간을 재지 못했다.
  String get communityResponseTimeFailed;

  /// 서버에 닿지 않아 응답 시간을 재지 못했다.
  String get communityResponseTimeUnreachable;

  /// 추가 화면의 제출 버튼.
  String get communityAddSubmit;

  /// 추가 화면을 닫는다(원래 커뮤니티로 돌아간다).
  String get communityAddClose;

  /// 표시 이름 저장.
  String get communitySave;

  /// 만료된 커뮤니티의 로그인 화면에서 다른 커뮤니티로 옮긴다.
  String get loginOtherCommunity;

  /// 첨부를 크게 보기.
  String get attachmentOpen;

  /// 첨부를 못 불러왔다. **조용히 빈칸을 두지 않는다.**
  String get attachmentFailed;

  /// 그림 넘겨 보기의 메뉴 — 닫고 그 그림이 달린 글을 연다.
  String get attachmentGoToMessage;

  /// HTML 첨부 카드의 아랫줄 — 종류와 크기. [size] 는 `formatBytes` 가 낸 값이다(i18n P3, 2026-10-10).
  String attachmentHtmlMeta(String size);

  /// 미리보기 버전 표기. {v} 를 번호로 바꾼다.
  String get artifactVersion;

  /// 고쳐 올린 안의 버전 표기.
  String get artifactVersionWithPrev;

  /// 옛 카드 알약 — 같은 안의 더 높은 버전이 있다.
  String get artifactLatest;

  /// 카드를 눌러 연다(접근성 이름).
  String get artifactOpen;

  /// 보는 화면 머리에 출처를 밝힌다.
  String get artifactMadeBy;

  /// 새 서명 경로를 받아 다시 연다.
  String get artifactReload;

  /// 닫기 버튼 이름.
  String get artifactClose;

  /// 여는 중.
  String get artifactLoading;

  /// 413.
  String get artifactTooLarge;

  /// 403.
  String get artifactForbidden;

  /// 404.
  String get artifactGone;

  /// 그 밖의 실패.
  String get artifactFailed;

  /// 페이지가 스스로 다른 주소로 가려 했다.
  String get artifactOpenedOutside;

  /// 미리보기 밖으로 넘기기 전 확인(security F2).
  String get artifactLeaveTitle;

  /// 미리보기 밖으로 넘기기 전 확인(security F2).
  String get artifactLeaveBody;

  /// 미리보기 밖으로 넘기기 전 확인(security F2).
  String get artifactLeaveOpen;

  /// 미리보기 밖으로 넘기기 전 확인(security F2).
  String get artifactLeaveCancel;

  /// 이미 고른 물음. 고른 것이 무엇인지는 옆에 그린다.
  String get askAnswered;

  /// 답하지 않기로 한 물음.
  String get askClosed;

  /// 카드의 직접 입력 칸. 선택지에 없는 답을 그 카드에만 쓴다.
  String get askWritePlaceholder;

  /// 직접 입력을 보내는 버튼.
  String get askWriteSend;

  /// 선택지 대신 직접 쓴 답의 머리. 데스크톱 `speech.ask.writtenBy` 와 같은 말이다.
  String askWrittenBy(String name);

  /// 쓴 사람을 모를 때의 머리 — 이름만 빠질 뿐 직접 쓴 답이라는 것은 그대로 말한다.
  String get askWrittenAnon;

  /// 거울 카드에서 직접 쓴 답의 글을 보러 원본 카드로 가는 링크.
  String get askWrittenSource;

  /// 사람이 카드를 누르지 않고 같은 스레드에 글로 답해 닫힌 물음(A′, 2026-10-09).
  String get askReplied;

  /// 물어본 쪽이 새 카드로 대신한 물음(`supersedes`).
  String get askSuperseded;

  /// 권한 요청 시한(24시간)이 지나 닫힌 카드(스레드 65f3b26e). [askExpiredHint] 와 한 줄로 그린다.
  String get askExpired;
  String get askExpiredHint;

  /// 글로 답한 뒤에도 고를 수 있게 선택지를 다시 펼치는 단추. [n] 은 선택지 수.
  String askPickAnyway(int n);

  /// 답하지 않기 버튼 — **보류할 수 없는 카드**(멈춤·특정 계정 앞 카드 등)에만 남는다. 없으면 그 카드를 닫을 길이
  /// 메시지를 지우는 것뿐이다. 보류할 수 있는 카드는 [askHold] 줄이 그 자리다.
  String get askDecline;

  /// 보류 줄(「지금은 안 고름」) — 카드 맨 끝의 한 줄. 옛 「답하지 않기」 자리다. [askHoldWhy] 는 그 아래 덧말.
  String get askHold;
  String get askHoldWhy;

  /// 보류를 보내는 중.
  String get askHoldBusy;

  /// 보류한 카드의 상태 줄 머리. [time] 은 보류한 시각(hh:mm, 모르면 빈 글).
  String askHeld(String time);

  /// 보류한 카드 — 내가 답할 사람이 아닐 때 누가 보류했는지.
  String askHeldBy(String name);

  /// 보류한 카드 — 내가 답할 사람일 때의 덧말.
  String get askHeldWhy;

  /// 서버가 보류를 거절했다(409) — 그 사이 답이 왔거나 닫혔다.
  String get askHoldRejected;

  /// 서버가 보류를 거절했다(409 `hold_not_allowed`) — 보류할 수 없는 카드.
  String get askHoldNotAllowed;

  /// 묶음 줄의 보류 링크.
  String get bundleHold;

  /// 나에게 온 물음. 강조해야 "내 차례"가 보인다.
  String get askToYou;

  /// 사람 아무나에게 온 물음.
  String get askToAnyone;

  /// 묶음 카드 머리 — 아직 정할 줄 [n] / 전체 [m].
  String bundleRemaining(int n, int m);

  /// 묶음 카드 머리 — 전부 정해짐.
  String bundleAllDone(int m);

  /// 「추천대로」 단추. [n] 은 추천이 하나뿐인 열린 줄 수.
  String bundleAcceptRecommended(int n);

  /// 「추천대로」 옆 설명 — 무엇이 빠지는지.
  String get bundleAcceptNote;

  /// 「추천대로」를 누른 뒤 보내기까지 남은 초(#1288 designer s2).
  String bundleAcceptPending(int n, int s);

  String get bundleAcceptCancel;

  /// 추천 선택지 표시.
  String get bundleRecommended;

  /// 원 스레드로 가서 글로 답한다.
  String get bundleReplyInThread;

  /// 권한 요청 줄 — 원 스레드에서만 정한다.
  String get bundleDecideInThread;
  String get bundleOriginalThread;
  String get bundleExpandToDecide;
  String get permApproveMandateElsewhere;
  String get permApproveNewMandateElsewhere;
  String get permStateAddedElsewhere;
  String permResultAddedElsewhere(String who);
  String permResultNewAddedElsewhere(String who);

  /// 원본을 읽는 중.
  String get bundleLoading;

  /// 원본 카드를 볼 수 없다(403 등).
  String get bundleUnavailable;

  /// 고른 줄.
  String bundleAnswered(String label, String name);

  /// 글로 답한 줄.
  String bundleReplied(String name);

  /// 요지 앞머리 — 관리 에이전트가 옮긴 말임을 밝힌다(security n1).
  String bundleNoteBy(String name);

  /// 일괄에서 빠진 까닭 — 되돌릴 수 없음.
  String get bundleSkipIrreversible;

  /// 일괄에서 빠진 까닭 — 추천 없음.
  String get bundleSkipNoRecommendation;

  /// 일괄에서 빠진 까닭 — 원 스레드 카드.
  String get bundleSkipLink;
  String get bundleSkipInThread;

  /// 일괄에서 빠진 까닭 — 실패.
  String get bundleSkipFailed;

  /// 이름을 모르는 계정.
  String get bundleSomeone;

  /// 스레드 화면 제목.
  String get threadTitle;

  /// 머리 제목을 누르면 고치기 시트가 열린다는 안내(접근성).
  String get threadTitleEditTooltip;

  /// 제목 고치기 시트의 머리.
  String get threadTitleSheetTitle;

  /// 고치기 시트의 도움말 — 지금 제목이 자동으로 붙은 것이다.
  String get threadTitleHelperAuto;

  /// 고치기 시트의 도움말 — 지금 제목을 사람이 정했다.
  String get threadTitleHelperManual;

  /// 고치기 시트의 도움말 — 제목이 없어 채널 이름이 보인다.
  String get threadTitleHelperNone;

  /// 제목 저장.
  String get threadTitleSave;

  /// 사람이 정한 제목을 비우고 자동 제목으로.
  String get threadTitleUseAuto;

  /// 고치기 취소.
  String get threadTitleCancel;

  /// 제목을 저장하지 못했다.
  String get threadTitleSaveFailed;

  /// 스레드 작성칸.
  String get threadReplyHint;

  /// 답글이 없는 루트.
  String get threadRepliesZero;

  /// 답글 하나.
  String get threadRepliesOne;

  /// 답글 여럿. `{n}` 이 수로 바뀐다 — 문장을 화면에서 조립하지 않는다.
  String get threadRepliesMany;

  /// 접두에 맞는 사람이 없다.
  String get mentionPickerEmpty;

  /// 본문의 멘션이 가리키는 대상을 모른다(지워졌거나, 모바일이 이름표를 안 받는 팀·집합).
  String get mentionUnknown;

  /// 시스템 메시지(입·퇴장·모델 지정)가 가리키는 계정을 모른다. `@` 를 붙이지 않는다 —
  /// 서버 시스템 줄의 문장 틀(i18n P5 ③) — 키는 `system_text.dart` 의 [systemI18nArgs] 와 같고, `{인자}` 를
  /// 채운다. 키를 모르면(이 앱이 서버보다 옛것) 본문으로 물러난다. 한국어 틀은 조사 자리표시자를 쓰지 않는다
  /// (모바일에는 받침 판정이 없다 — 영문 이름 뒤 「 가」 꼴, 서버 본문과 같다).
  Map<String, String> get systemTemplates;

  /// API 막힘 사유 code → 말(데스크톱 `blocked.why.*` 와 같은 9개, designer n5). 모르는 code 는 표에 없고,
  /// 그때 화면은 code 글자를 그대로 보인다(security n2).
  Map<String, String> get blockedWhy;

  /// 자격 길 줄(P2 s47)의 까닭 — 선호 빗나감 `miss.<갈래>`, 단계 넘어감 `reason.<갈래>`. 데스크톱 `credRoute.*` 와 같다.
  /// 모르는 갈래면 줄 전체가 본문으로 물러난다(`credRouteArgs`).
  Map<String, String> get credRouteWhy;

  /// 연결 이름으로 부를 수 없는 선호(모델만 골랐거나 같은 연결에서 AI 도구만 바뀜)를 부르는 말. 데스크톱 `credRoute.prefUnnamed` 와 같다.
  String get credRoutePrefUnnamed;

  /// 턴에 지정한 연결의 이름(따옴표째) · 지정한 뒤 지워진 연결. 데스크톱 `credRoute.pickNamed`·`credRoute.pickUnnamed` 와 같다.
  String credRoutePickNamed(String name);
  String get credRoutePickUnnamed;

  /// 구독과 API 키 사이를 넘었을 때만 까닭 뒤에 붙는다. 데스크톱 `credRoute.crossed.*` 와 같다.
  String get credRouteCrossedToApiKey;
  String get credRouteCrossedToSubscription;

  /// 「꼭 이 연결로」 때문에 시작하지 않은 턴. [name] 이 없으면 지워진 연결이다. 데스크톱 `credRoute.stop` 과 같다.
  String credRouteStop(String agent, String? name, String why);

  /// 「꼭 이 연결로」 표시가 없던 지정 때문에 시작하지 않은 턴. 데스크톱 `credRoute.stopPicked` 와 같다.
  String credRouteStopPicked(String agent, String? name, String why);

  /// 선호 연결의 종류. 데스크톱 `prefKind.*` 와 같다.
  String get prefKindSubscription;
  String get prefKindApiKey;

  /// 스레드 모델 줄에서 모델을 비웠을 때의 값. 데스크톱 `threadModel.harnessDefault`·`threadModel.settingsModel` 과 같다.
  String get threadModelHarnessDefault;
  String get threadModelSettingsModel;

  /// 시스템 줄은 부르는 말이 아니다(`fillSystemAccount`).
  String get systemAccountUnknown;

  /// 시스템 줄 C안 — 응답 줄의 작성자 이름·배지, 기록 줄의 화면 읽기 머리말, 대상 칩(`{name}`).
  String get systemAuthor;
  String get systemBadge;
  String get systemNotice;
  String get systemAboutPost;
  String get systemAboutRequest;

  /// 대상 칩이 링크일 때 접근 이름 뒤에 붙는 말 — 「jaebin 의 글에 대해, 원 글 열기」.
  String get systemOpenOriginal;

  // ── P0 ───────────────────────────────────────────────────────────────
  /// 로그인 화면 제목.
  String get loginTitle;

  /// 로그인 아이디 입력칸.
  String get loginIdLabel;

  /// 비밀번호 입력칸.
  String get loginPasswordLabel;

  /// 로그인 버튼.
  String get loginSubmit;

  /// 서버가 자격증명을 거절했다. **무엇이 틀렸는지 말하지 않는다** — 아이디가 있는지 없는지를 알려 주면 계정 목록을 훑을 수 있다.
  String get loginErrorRejected;

  // ── 비밀번호 재설정 코드(스레드 a6017542, 서버 #1409) ──────────────────────
  String get loginForgot;
  String get pwresetGuideTitle;
  String get pwresetGuideBody;
  String get pwresetGuideStep1;
  String get pwresetGuideStep2;
  String get pwresetGuideNote;
  String get pwresetGuideHaveCode;
  String get pwresetGuideClose;
  String get pwresetGuideNoAdminSummary;
  String get pwresetGuideNoAdminBody;
  String get pwresetFormTitle;
  String get pwresetFormCode;
  String get pwresetFormCodeHint;
  String get pwresetFormNewPassword;
  String get pwresetFormConfirm;
  String get pwresetFormTooShort;
  String get pwresetFormTooLong;
  String get pwresetFormMismatch;
  String get pwresetFormSubmit;
  String get pwresetFormSubmitting;
  String get pwresetFormInvalid;
  String get pwresetFormLimited;
  String get pwresetFormUnsupported;
  String get pwresetNoticeIssuedDetail;
  String get pwresetNoticeUsedDetail;
  String get pwresetNoticeUnknownAdmin;
  String get pwresetNoticeRevokedTag;
  String get pwresetNoticeAck;
  String pwresetNoticeIssued(String by, String when);
  String pwresetNoticeUsed(String by, String when);


  /// 서버에 닿지 못했다. 자격증명 문제와 **갈라서** 말한다 — 사람이 할 일이 다르다.
  String get loginErrorUnreachable;

  /// 로그아웃.
  String get signOut;

  /// 채널 목록 화면 제목.
  String get channelsTitle;

  /// 들어가 있는 채널이 하나도 없다.
  String get channelsEmpty;

  /// 채널에 말이 하나도 없다.
  String get messagesEmpty;

  /// 작성칸의 자리 표시. `{name}` 은 "# task" 처럼 채널 표시 이름(DM 은 상대 이름)이다.
  /// 개정판 3.4: 짧게 어디로 가는지만 말한다 — `@` 는 쳐 보면 후보 줄이 뜬다.
  String get composerHint;

  /// 보내기 버튼의 접근성 이름.
  String get composerSend;

  /// 고정 멘션 줄의 접근성 이름 — 이 작성칸이 다음 글에서도 저절로 부르는 상대들.
  String get stickyMentionsLabel;

  /// 고정 멘션 칩 × 의 설명. {handle} 은 `@forge` 꼴.
  String get stickyMentionRemove;

  /// 자동 멘션 칩 × 의 설명 — 설정을 지우지 않고 **이번 글에서만** 뺀다. {handle} 은 `@forge` 꼴.
  String get autoMentionSkip;

  /// "이 채널의 에이전트"(`available`) 칩의 설명 — 누르면 고정되어 다음 글부터 부른다.
  String get channelAgentTitle;

  /// 모델 지정(서버 079): "기본" 칩 — 이 에이전트의 설정 모델로 돈다.
  String get modelDefault;

  /// 모델 지정(서버 079): 스레드에 지정된 값임을 밝히는 꼬리.
  String get modelThreadSet;

  /// 모델 지정(087): **에이전트가** 정한 지정의 꼬리. {handle} 은 정한 에이전트(`@lead 지정`).
  String get modelAgentSet;

  /// 모델 지정(087): 정한 에이전트를 모를 때(지워졌거나 목록에 없음)의 꼬리.
  String get modelAgentSetUnknown;

  /// 모델 지정(서버 079): 지정이 하나도 없는 스레드의 접힌 칩.
  String get modelAllDefault;

  /// 모델 지정(서버 079): 빠른 줄의 마지막 칩 — 바텀시트를 연다.
  String get modelMore;

  /// 모델 지정(서버 079): effort 칸 이름.
  String get modelEffort;

  /// 모델 지정(서버 079): effort 를 비워 둘 때의 이름.
  String get modelEffortDefault;

  /// 모델 지정(서버 079): 에이전트 기본값을 밝히는 줄의 머리.
  String get modelAgentDefault;

  /// 모델 지정(서버 079): 에이전트 설정도 비었을 때.
  String get modelHarnessDefault;

  /// 모델 지정(서버 079): 비용 도움말(주간 한도·캐시·문맥).
  String get modelCostNote;

  /// 모델 지정(서버 079): 스레드 지정은 다음 턴부터다.
  String get modelNextTurn;

  /// 스레드에서 연결의 모델 고르기 — 데스크톱 `lineModel.thread.*` 와 같은 말이다.
  String get modelLineLabel;
  String get modelLineAny;
  String get modelLineNow;
  String get modelLineAnyNote;
  String get modelLineKeeps;
  String get modelLineResetOnly;
  String get modelLineResetKeeps;
  String get modelLineTier;
  String get modelLinePick;
  String get modelLineFirst;
  String get modelLineOwnerOnly;
  String get modelLineCost;
  String get modelLineFailed;
  String get modelLineLocal;

  /// 모델 지정(서버 079): 지정을 푼다.
  String get modelReset;

  /// 모델 지정(서버 079): 고른 값을 적용한다.
  String get modelApply;

  /// 모델 지정(서버 079): 목록 밖 이름을 직접 적는 칸.
  String get modelCustom;

  /// 모델 지정(서버 079): 하네스가 바뀐 지정.
  String get modelStale;

  /// 모델 지정(서버 079): 바텀시트 제목(스레드 칩). {handle} 자리에 @handle.
  String get modelSheetTitleThread;

  /// 모델 지정(서버 079): 바텀시트 제목(작성칸 칩).
  String get modelSheetTitleComposer;

  /// 모델 지정(서버 079): 빠른 줄 맨 앞 라벨.
  String get modelQuickLabel;

  /// 모델 지정(서버 079): 이어받은 스레드 지정을 푼다.
  String get modelClearThread;

  /// 모델 지정(서버 079): 무효 지정 안내. {harness} 는 지금 하네스.
  String get modelStaleDetail;

  /// 모델 지정(서버 079): 무효 지정을 다시 고른다.
  String get modelRepick;

  /// 모델 요약 칩(에이전트 4명 이상): 지정이 하나도 없을 때.
  String get modelSummaryAllDefault;

  /// 모델 요약 칩의 머리(`모델 opus·high 2 · 기본 36`).
  String get modelSummaryHead;

  /// 모델 요약 칩: 기본으로 도는 에이전트 수. {n} 은 수.
  String get modelSummaryDefaultCount;

  /// 모델 요약 칩: 지정 값이 셋보다 많을 때 종류 수로 접는다. {n} 은 종류 수.
  String get modelSummaryKinds;

  /// 모델 요약 시트 머리. {total} 은 에이전트 수, {set} 은 지정 수.
  String get modelSummarySheetHeader;

  /// 모델 요약 시트 거르개: 지정된 것만. {n} 은 수.
  String get modelFilterSetOnly;

  /// 모델 요약 시트 거르개: 전부. {n} 은 수.
  String get modelFilterAll;

  /// 소켓이 붙어 있다.
  String get connectionOnline;

  /// 처음 붙는 중.
  String get connectionConnecting;

  /// 끊겼지만 **기다리면 낫는** 부류다.
  String get connectionReconnecting;

  /// 기다려도 안 낫는다. 다시 로그인해야 한다.
  String get connectionDead;

  /// 키체인에 못 썼다. **두 가지를 다 말한다** — 지금은 쓸 수 있다는 것과, 앱을 다시 켜면 다시 로그인해야 한다는 것. 앞만 말하면 무엇이 걸린 일인지 모르고, 뒤를 빼면 다음 기동의 로그아웃이 이유 없는 로그아웃으로 남는다.
  String get noticeSessionNotSaved;

  /// 에이전트 계정임을 나타내는 짧은 표. 사람과 갈라 보여야 누구를 부르는지 안다.
  String get agentBadge;

  /// 자동화가 올린 글의 이름줄 칩(데스크톱 `message.automation.chip` 과 같은 말). 사람이 친 글과 가른다.
  String get automationChip;

  /// 자동화 글 알약(접힘)을 펼치는 버튼의 읽기 이름. 화면에는 「⚡ 이름 ›」만 보인다.
  String automationPillExpand(String name);

  /// 펼친 자동화 글 알약을 접는 버튼의 읽기 이름.
  String automationPillCollapse(String name);

  // ── 푸시 알림 ──────────────────────────────────────────────────────────
  /// 첫 로그인 뒤 한 번 뜨는 안내 시트의 제목. OS 권한 창보다 먼저 이유를 말한다.
  String get pushPromptTitle;

  /// 안내 시트 본문. 무엇이 울리는지(부를 때·답할 때)만 말한다.
  String get pushPromptBody;

  /// OS 권한 창을 띄우는 버튼.
  String get pushPromptEnable;

  /// 지금은 묻지 않는다. 다시 띄우지 않는다.
  String get pushPromptLater;

  /// 나 화면의 알림 절 머리.
  String get pushSection;

  /// 권한을 아직 묻지 않았을 때 「알림」 줄의 설명.
  String get pushNotAsked;

  /// OS 권한 창을 띄우는 버튼.
  String get pushTurnOn;

  /// 권한이 거부됐을 때 「알림」 줄의 설명.
  String get pushDenied;

  /// iOS 설정 앱의 이 앱 화면으로 보내는 버튼.
  String get pushOpenSettings;

  /// 커뮤니티별 알림 스위치가 켜져 있을 때의 설명.
  String get pushCommunityOn;

  /// 커뮤니티별 알림 스위치가 꺼져 있을 때의 설명.
  String get pushCommunityOff;

  /// 알림에 글 내용을 싣는 스위치의 이름(나 › 알림).
  String get pushPreview;

  /// 그 스위치의 설명 — 켜면 내용이 Apple 을 지난다는 것을 말한다.
  String get pushPreviewHint;

  // ── 찾기 ─────────────────────────────────────────────────────────────
  /// 메시지 찾기를 여는 버튼(탭 막대 오른쪽·채널/스레드 머리)의 이름.
  String get searchButton;

  /// 찾기 입력칸이 비었을 때.
  String get searchHint;

  /// 찾기 화면을 닫는다.
  String get searchCancel;

  /// 범위 칩: 볼 수 있는 대화 전부.
  String get searchScopeAll;

  /// 범위 칩: 지금 연 스레드 안.
  String get searchScopeThread;

  /// 아직 찾을 말을 덜 쳤다(두 글자부터 서버에 보낸다).
  String get searchStart;

  /// 맞는 것이 없다. {q} 는 찾은 말.
  String get searchNoResults;

  /// 두 글자로 찾아 0건일 때 — 서버는 두 글자를 낱말 앞부분으로만 맞춘다.
  String get searchTwoLetterHint;

  /// 범위를 좁혀 0건일 때 전체로 넓히는 버튼.
  String get searchEverywhere;

  /// 첫 결과를 못 받았다.
  String get searchFailed;

  /// 다음 결과 묶음을 못 받았다.
  String get searchMoreFailed;

  /// 결과 줄: 그 말이 스레드 답글이다.
  String get searchInThread;

  /// 빈 찾기 화면: 최근 찾은 말 묶음의 머리.
  String get searchRecent;

  /// 최근 찾은 말을 모두 지우는 버튼.
  String get searchRecentClear;

  /// 최근 찾은 말 하나를 지우는 버튼의 이름.
  String get searchRecentRemove;

  /// 이름이 맞는 채널·DM 묶음의 머리.
  String get searchShortcuts;

  /// 결과 머리 줄의 건수. `{n}` 은 받은 수.
  String get searchCount;

  /// 더 있을 때의 건수(`{n}+`).
  String get searchCountMore;

  /// 순서 메뉴 단추의 이름(VoiceOver).
  String get searchSort;

  /// 순서: 관련도순 · 최신순과 그 한 줄 설명.
  String get searchSortRelevance;
  String get searchSortRelevanceHint;
  String get searchSortRecent;
  String get searchSortRecentHint;

  // ── 사용 허용(폰은 보기와 거두기) · 누구의 일 — 문구는 데스크톱 `use.*`·`agentTurns.by*`·`toolAllow.*` 와 같다 ──
  String get useHeading;
  String get useListFailed;
  String get useListFailedHint;
  String get useKeep;
  String get useClose;
  String get useOwnerOnlyHead;
  String useOwnerOnlyHow(String owner, String who, String agent);
  String get useStage1;
  String get useStage2;
  String get useStage3;
  String get useNone;
  String get useKindPerson;
  String get useKindGroup;
  String get useSubjectChannelMembers;
  String get useSubjectAnyone;
  String get useSubjectSomeone;
  String get useSubjectSomeGroup;
  String get usePlaceAll;
  String get usePlaceHidden;
  String usePlaceOnlyIn(String place);
  String useUntil(String day);
  String get useNoExpiry;
  String useBelowGroup(String group);
  String useItemSecret(String name);
  String useItemApi(String name);
  String get useItemMemory;
  String useItemMcp(String name);
  String get useItemNone;
  String get useItemWideNone;
  String get useOnlyMe;
  String useOnlyOwner(String owner);
  String get useOnlyMeHint;
  String get useFailOff;
  String useRevokeTitle(String who);
  String useRevokeTitleExpired(String who);
  String useRevokeChangedTitle(String who);
  String useRevokeRefusedTitle(String who);
  String get useRevokeChangedHead;
  String useRevokeUnknownAdmin(String owner);
  String get useRevokeRevives;
  String get useRevokeHigh;
  String get useRevokeDo;
  String useRevokeDoOne(String who);
  String useRevokeDoRemains(String stage);
  String useRevokeDoRevive(String stage);
  String useRevokeDoRise(String stage);
  String get useRevokeBlind;
  String get useRevokeRecheck;
  String get useRevokeAgain;
  String useRevokeFailed(String who);
  String useRevokeBusy(String who);
  String get useRevokeUnsure;
  String useStageShort(String n);
  String useLockFirst(String what);
  String useLockFirstGroup(String what);
  String useGrowStage(String stage);
  String useGrowStageItems(String stage, String items);
  String useGrowItems(String items);
  String useGrowItemsPaused(String items);
  String get useGrowExpiryNone;
  String get useGrowExpiryLater;
  String useRevokeHead(String what);
  String useRevokeHeadNow(String what);
  String useRevokeRemains(String stage);
  String useRevokeRemainsWider(String stage);
  String get useRevokeUnknownHead;
  String get useRevokeUnknownOwner;
  String useRevokeOpenedNow(String place);
  String get useRevokeAskAgain;
  String useRevokeBackTo(String stage);
  String get useRevokeRefusedOwner;
  String useRevokeDoItems(String kind);
  String get useRevokeDoExpiryNone;
  String get useRevokeDoExpiryLater;
  String useRevokeDoMoreItems(String kind);
  String get useRevokeDoMoreExpiry;
  String get useItemKindSecret;
  String get useItemKindApi;
  String get useItemKindMemory;
  String get useItemKindMcp;
  String get useItemKindMixed;
  String get useChangeStage;
  String get useChangeItems;
  String get useChangeExpiry;
  String get useChangeSame;
  String get useChangeUp;
  String get useChangeDown;
  String get useChangeItemsUp;
  String get useChangeItemsDown;
  String get useChangeItemsOff;
  String get useChangeExpiryUp;
  String get useChangeExpiryNew;
  String get useChangeExpiryDown;
  String get useChangeNone;
  String useChangeCount(String n);
  String useChangeEnded(String day);
  String useChangePaused(String item);
  String get useChangeNothing;
  String get useWhyNone;
  String get useWhyPerson;
  String useWhyGroup(String group);
  String useWhyGroupAgain(String group);
  String get useWhyChannelMembers;
  String get useWhyAnyone;
  String useDoneRevoked(String who);
  String useDoneStopping(String who, String n);
  String useDoneLost(String who, String n, String device);
  String agentTurnsByName(String name);
  String agentTurnsByTwo(String a, String b);
  String agentTurnsByMeAnd(String name);
  String agentTurnsByMany(String name, String n);
  String agentTurnsByMeAndMany(String n);
  String get agentTurnsBySomeone;
  String get agentTurnsByUnknown;
  String get toolAllowHeading;
  String get toolAllowForMine;
  String toolAllowForOther(String name);
  String get toolAllowForUnknown;
  String get toolAllowForHidden;
  String get toolAllowRevokeHiddenTitle;
  String toolAllowRevokeTitle(String rule);
  String toolAllowRevokeDetail(String handle);
  String get toolAllowUnknownChannel;
  String useTitle(String agent);
  String useOpenAria(String agent);
  String get useNoteMine;
  String useNoteOwner(String owner);
  String get useDesktopOnly;
  String get useEditDesktop;
  String useItemCount(String n);
  String get useItemCountNone;
  String useDaysLeft(String n);
  String get useEnded;
  String useEndedOn(String day);
  String useEndedThen(String stage);
  String useEndedThenGroup(String stage);
  String get useRevokeThis;
  String get useLabelItems;
  String get useLabelWhere;
  String get useLabelUntil;
  String get useLabelBy;
  String get useLabelFor;
  String get useLockedGrows;
  String get useLowerDesktop;
  String get useStopsSoon;
  String get useRevoking;
  String get useGone;
  String get useRecheckFailed;
  String toolAllowPhoneTitle(String agent);
  String toolAllowPhoneBy(String name, String day);
  String get toolAllowLoadFailed;
  String get toolAllowEmpty;
  String get toolAllowRevokeFailed;
  String get toolAllowRevokeUnsure;
  String get toolAllowRevoked;
  String useDay(int month, int day);
}

/// **영어와 같아도 되는 키.** 고유명사처럼 번역이 존재하지 않는 것들이다.
///
/// 이 목록이 없으면 "ko 를 비워 두지 않는다"(§7-2)를 지키는 시험이 `appName` 에서
/// 무조건 빨개지고, 그 시험을 끄면 진짜로 번역이 빠진 키도 함께 통과한다. 예외를
/// **값으로** 적어 두는 것이 시험을 끄는 것보다 낫다 — 늘어나면 눈에 보인다.
const Set<String> i18nAllowSameAsEnglish = {
  // 항목 이름표 「API …」·「MCP …」 — 약어라 두 언어가 같다(데스크톱 `use.item.*`).
  'useItemApi',
  'useItemMcp',
  'useItemKindMcp',
  // 결과물 줄 앞 표지 「PR」 — 약어라 두 언어가 같다(s132 E designer 3, 데스크톱 `thread.results.label.merge`).
  'resultsLabelPr',
  // 띠 칩 「🎨 N」·「PR N」 — 그림 글자·약어와 수뿐이라 두 언어가 같다(데스크톱 `speech.band.chip.*`).
  'bandChipPreviews',
  'bandChipMerges',
  // 작업 로그 긴 구간의 기간 「{from}–{to} ({duration})」 — 시각·길이뿐이라 두 언어가 같다(데스크톱 `speech.lane.period`).
  'lanePeriod',
  // 카드 B 상태 줄 — 기호·선택지 이름·시각·계정 이름뿐이라 두 언어가 같다(Q4 designer a).
  'cardAnswered',
  'cardAnsweredBy',
  // 번호·기호뿐인 계획판 표기 — 두 언어가 같다(데스크톱 `plan.sum.cycle`·`plan.row.pr`·`plan.why.pr`).
  'planSumCycle',
  'planRowPr',
  'planRowMore',
  'planStartRowTo',
  'planWhyPr',
  // 계획판 기호 표기 — 글자 없이 기호·숫자·제목만이라 두 언어가 같다(데스크톱 `plan.moreGroups`·`plan.pill.done`·`plan.pill.count`).
  'planPillDone',
  'planPillCount',
  // 시스템 줄의 작성자 이름 — 앱 이름이라 번역하지 않는다(appName 과 같은 고유명사).
  'systemAuthor',
  // 버전 표기 `v3` — 기호라 두 언어가 같다(데스크톱 `artifact.card.version` 과 같다).
  'artifactVersion',
  // 고유명사.
  'appName',
  // 「라벨 · 이름」 — 조사를 빼려고 기호로만 잇는다(#1288 designer n1). 두 언어 모두 같은 꼴이다.
  'bundleAnswered',
  // 「#채널 → 섹션」 — 화살표 기호로만 잇는다(designer s2 시안 문구). 두 언어 모두 같은 꼴이다.
  'sectionMoved',
  // 주소 예시다. 번역할 말이 없다 — `https://example.com` 은 어느 언어에서도 같다.
  'connectServerUrlHint',
  // 파일 형식 이름 `HTML` 과 크기뿐이다. 번역하지 않는 이름이다(데스크톱 `artifact.card.html` 도 두 언어 `HTML`).
  'attachmentHtmlMeta',
};

/// 키 → 값 표로 펼친다. **시험이 문구를 훑는 유일한 통로**다.
///
/// Dart 에는 런타임 리플렉션이 없다(Flutter 에서는 특히). 그래서 getter 를 자동으로
/// 열거할 수 없고, 이 함수가 **열거의 한 곳**이 된다.
///
/// 그러므로 새 문구를 더할 때는 세 곳이다: [Strings] 의 getter · `en`/`ko` 의 구현 ·
/// **여기**. 앞의 둘은 컴파일러가 강제하고 여기는 강제하지 못한다 — 빠뜨리면 그 키는
/// 시험의 눈 밖에 있게 된다. 줄 하나이므로 함께 적는다.
Map<String, String> stringsToMap(Strings s) => {
      'appName': s.appName,
      'connectTitle': s.connectTitle,
      'connectServerUrlLabel': s.connectServerUrlLabel,
      'connectServerUrlHint': s.connectServerUrlHint,
      'connectContinue': s.connectContinue,
      'connectErrorEmpty': s.connectErrorEmpty,
      'connectErrorMalformed': s.connectErrorMalformed,
      'connectErrorInsecure': s.connectErrorInsecure,
      'commonLoading': s.commonLoading,
      'commonBack': s.commonBack,
      'commonRetry': s.commonRetry,
      'attachmentAdd': s.attachmentAdd,
      'reactionAdd': s.reactionAdd,
      'messageReplyInThread': s.messageReplyInThread,
      'messageCopyLink': s.messageCopyLink,
      'messageCopyBody': s.messageCopyBody,
      'messageLinkCopied': s.messageLinkCopied,
      'messageBodyCopied': s.messageBodyCopied,
      'messageCopyFailed': s.messageCopyFailed,
      'codeCopy': s.codeCopy,
      'codeCopied': s.codeCopied,
      'codeCopiedToast': s.codeCopiedToast,
      'messageMarkUnread': s.messageMarkUnread,
      'messageMarkedUnread': s.messageMarkedUnread,
      'threadStatusReceived': s.threadStatusReceived,
      'threadStatusRunning': s.threadStatusRunning,
      'threadStatusWaiting': s.threadStatusWaiting,
      'threadStatusMyTurn': s.threadStatusMyTurn,
      'threadStatusStuck': s.threadStatusStuck,
      'threadStatusDone': s.threadStatusDone,
      'threadStatusStopped': s.threadStatusStopped,
      'threadStatusSomeone': s.threadStatusSomeone,
      'messagePostToChannel': s.messagePostToChannel,
      'messageRecallFromChannel': s.messageRecallFromChannel,
      'messagePostedToChannel': s.messagePostedToChannel,
      'messageRecalledFromChannel': s.messageRecalledFromChannel,
      'messageEdit': s.messageEdit,
      'messageEditSave': s.messageEditSave,
      'messageEditCancel': s.messageEditCancel,
      'messageDelete': s.messageDelete,
      'messageDeleteConfirmTitle': s.messageDeleteConfirmTitle,
      'messageDeleteConfirmBody': s.messageDeleteConfirmBody,
      'messageDeleteConfirm': s.messageDeleteConfirm,
      'messageActionFailed': s.messageActionFailed,
      'mentionAdd': s.mentionAdd,
      'attachmentUploadFailed': s.attachmentUploadFailed,
      'attachmentRemove': s.attachmentRemove,
      'attachmentRemoveNamed': s.attachmentRemoveNamed('{name}'),
      'attachLibrary': s.attachLibrary,
      'attachCamera': s.attachCamera,
      'attachFile': s.attachFile,
      'attachCameraUnavailable': s.attachCameraUnavailable,
      'cameraDeniedTitle': s.cameraDeniedTitle,
      'cameraDeniedBody': s.cameraDeniedBody,
      'cameraDeniedClose': s.cameraDeniedClose,
      'cameraDeniedOpenSettings': s.cameraDeniedOpenSettings,
      'cameraOpenFailed': s.cameraOpenFailed,
      'linkConfirmTitle': s.linkConfirmTitle,
      'messageLinkGone': s.messageLinkGone,
      'messageLinkForbidden': s.messageLinkForbidden,
      'messageLinkFailed': s.messageLinkFailed,
      'msgRefLocked': s.msgRefLocked,
      'msgRefDeleted': s.msgRefDeleted,
      'msgRefMissing': s.msgRefMissing,
      'msgRefFailed': s.msgRefFailed,
      'attRefFailed': s.attRefFailed,
      'msgRefAbove': s.msgRefAbove,
      'msgRefSemantics': s.msgRefSemantics,
      'msgRefOpen': s.msgRefOpen,
      'msgRefOpenThread': s.msgRefOpenThread,
      'msgRefCopyLink': s.msgRefCopyLink,
      'msgRefAgent': s.msgRefAgent,
      'msgRefPerson': s.msgRefPerson,
      'msgRefThread': s.msgRefThread,
      'msgRefAttachments': s.msgRefAttachments,
      'msgRefLockedSub': s.msgRefLockedSub,
      'msgRefLockedBody': s.msgRefLockedBody,
      'msgRefDeletedSub': s.msgRefDeletedSub,
      'msgRefMissingSub': s.msgRefMissingSub,
      'msgRefFailedSub': s.msgRefFailedSub,
      'msgRefHint': s.msgRefHint,
      'linkConfirmOpen': s.linkConfirmOpen,
      'linkConfirmCancel': s.linkConfirmCancel,
      'markdownTableMoreRows': s.markdownTableMoreRows,
      'linkUserInfoWarning': s.linkUserInfoWarning,
      'linkNonAsciiWarning': s.linkNonAsciiWarning,
      'loadFailedServer': s.loadFailedServer,
      'loadFailedForbidden': s.loadFailedForbidden,
      'dayToday': s.dayToday,
      'dayYesterday': s.dayYesterday,
      'dayDate': s.dayDate,
      'mentionDeniedLine': s.mentionDeniedLine,
      'loadFailedHint': s.loadFailedHint,
      'messagesLoadFailed': s.messagesLoadFailed,
      'threadLoadFailed': s.threadLoadFailed,
      'threadRootMissing': s.threadRootMissing,
      'threadLatestReplies': s.threadLatestReplies,
      'threadLatestLoadFailed': s.threadLatestLoadFailed,
      'threadLatestNewReplies': s.threadLatestNewReplies,
      'threadJumpLatest': s.threadJumpLatest,
      'threadJumpNew': s.threadJumpNew,
      'threadJumpA11y': s.threadJumpA11y,
      'threadJumpA11yNew': s.threadJumpA11yNew,
      'channelJumpLatest': s.channelJumpLatest,
      'channelJumpNew': s.channelJumpNew,
      'channelJumpA11y': s.channelJumpA11y,
      'channelJumpA11yNew': s.channelJumpA11yNew,
      'channelNewDivider': s.channelNewDivider,
      'threadNewDivider': s.threadNewDivider,
      'messagesEmptyHint': s.messagesEmptyHint,
      'channelStartLine': s.channelStartLine,
      'olderLoadFailed': s.olderLoadFailed,
      'bootUnreachableTitle': s.bootUnreachableTitle,
      'connectionLostBand': s.connectionLostBand,
      'connectionRetryNow': s.connectionRetryNow,
      'connectionSignInAgain': s.connectionSignInAgain,
      'sendFailed': s.sendFailed,
      'sending': s.sending,
      'resend': s.resend,
      'discard': s.discard,
      'sendWaitsForUpload': s.sendWaitsForUpload,
      'askFailed': s.askFailed,
      'permMandateChip': s.permMandateChip,
      'permAskAddLine': s.permAskAddLine,
      'permAskCommand': s.permAskCommand,
      'permApproveThisRun': s.permApproveThisRun,
      'permAskNewMandate': s.permAskNewMandate,
      'permApproveMandate': s.permApproveMandate,
      'permApproveNewMandate': s.permApproveNewMandate,
      'permApproveOnce': s.permApproveOnce,
      'permApproveTurn': s.permApproveTurn,
      'permLimitTurn': s.permLimitTurn,
      'permStateTurn': s.permStateTurn,
      'permStateThisRun': s.permStateThisRun,
      'permStateWeek': s.permStateWeek,
      'permStateWeekEnded': s.permStateWeekEnded,
      'permCapCommand': s.permCapCommand,
      'permCapTool': s.permCapTool,
      'permCapMerge': s.permCapMerge,
      'permCapBypass': s.permCapBypass,
      'permDeny': s.permDeny,
      'permOnceOperatorPicks': s.permOnceOperatorPicks,
      'permStateAdded': s.permStateAdded,
      'permStateOnce': s.permStateOnce,
      'permStateDenied': s.permStateDenied,
      'permStateExpired': s.permStateExpired,
      'permStateSuperseded': s.permStateSuperseded,
      'permOpenNewCard': s.permOpenNewCard,
      'permStateMandateEnded': s.permStateMandateEnded,
      'permYouCanDecide': s.permYouCanDecide,
      'permDecideByUnknown': s.permDecideByUnknown,
      'permDecideByOwnerUnnamed': s.permDecideByOwnerUnnamed,
      'permDecideBySwitchOffUnnamed': s.permDecideBySwitchOffUnnamed,
      'permDecideByListUnnamed': s.permDecideByListUnnamed,
      'permDecideByChannelUnnamed': s.permDecideByChannelUnnamed,
      'permDecideByCommunityUnnamed': s.permDecideByCommunityUnnamed,
      'permReachAll': s.permReachAll('x', 2),
      'permReachHere': s.permReachHere('x', 2),
      'permAlsoWaiting': s.permAlsoWaiting,
      'permAlsoUnnamed': s.permAlsoUnnamed(2),
      'permAlsoPlaces': s.permAlsoPlaces(2),
      'permWorkRow': s.permWorkRow,
      'permWorkApplies': s.permWorkApplies,
      'permWorkUntilRow': s.permWorkUntilRow,
      'permWorkAppliesMine': s.permWorkAppliesMine,
      'permWorkAppliesTheirs': s.permWorkAppliesTheirs,
      'permWorkEveryone': s.permWorkEveryone,
      'permWorkAgentUnnamed': s.permWorkAgentUnnamed,
      'permWorkLoading': s.permWorkLoading,
      'permWorkFailed': s.permWorkFailed,
      'permWorkUnnamed': s.permWorkUnnamed,
      'permWorkHidden': s.permWorkHidden,
      'permWorkHiddenEnded': s.permWorkHiddenEnded,
      'permWorkAdd': s.permWorkAdd,
      'permWorkClosed': s.permWorkClosed,
      'permWorkNotMine': s.permWorkNotMine,
      'permWorkNotPending': s.permWorkNotPending,
      'permWorkNone': s.permWorkNone,
      'permWorkElsewhere': s.permWorkElsewhere,
      'permWorkDenyOnly': s.permWorkDenyOnly,
      'permWorkDenyOnlyRequester': s.permWorkDenyOnlyRequester,
      'permWorkDenyOnlyClosed': s.permWorkDenyOnlyClosed,
      'permWorkHead': s.permWorkHead,
      'permStateAddedWork': s.permStateAddedWork,
      'permStateWorkRevoked': s.permStateWorkRevoked,
      'permWorkRemoveOnDesktop': s.permWorkRemoveOnDesktop,
      'permWorkOwnerRemoves': s.permWorkOwnerRemoves,
      'permOldMerge': s.permOldMerge,
      'permOldMergeDenyOnly': s.permOldMergeDenyOnly,
      'permOldMergeRefused': s.permOldMergeRefused,
      'permDecideLevel': s.permDecideLevel(2),
      'permDecideOnlyOwner': s.permDecideOnlyOwner('o'),
      'permDecideOnlyOwnerUnnamed': s.permDecideOnlyOwnerUnnamed,
      'permDecideOwner': s.permDecideOwner('o'),
      'permDecideNoWeek': s.permDecideNoWeek('o'),
      'permDecideWeekOnlyHead': s.permDecideWeekOnlyHead,
      'permDecideWeekOnlyWhy': s.permDecideWeekOnlyWhy('o'),
      'permDecideNotAsker': s.permDecideNotAsker,
      'permDecideAskerUnknown': s.permDecideAskerUnknown,
      'permDecideChecking': s.permDecideChecking,
      'permDecideCheckFailed': s.permDecideCheckFailed,
      'permDecideRecheck': s.permDecideRecheck,
      'permDecideRefused': s.permDecideRefused('o'),
      'permDecideMoved': s.permDecideMoved(2),
      'permDecideMovedNoWeek': s.permDecideMovedNoWeek(2),
      'permDecideOnceLeft': s.permDecideOnceLeft,
      'permDecideEnded': s.permDecideEnded,
      'permDecideChanged': s.permDecideChanged,
      'permDecideNotAccepted': s.permDecideNotAccepted,
      'permDecideMaybeChanged': s.permDecideMaybeChanged,
      'cardCaptionGrantOnce': s.cardCaptionGrantOnce,
      'cardCaptionGrantWeek': s.cardCaptionGrantWeek,
      'permErrForbidden': s.permErrForbidden,
      'permErrMandateUnavailable': s.permErrMandateUnavailable,
      'permViaChat': s.permViaChat,
      'permMirrorNeutral': s.permMirrorNeutral,
      'permOpenOriginal': s.permOpenOriginal,
      'permMirrorTitle': s.permMirrorTitle('A'),
      'permMirrorDecide': s.permMirrorDecide,
      'permOpenOriginalCard': s.permOpenOriginalCard,
      'permMirrorOf': s.permMirrorOf,
      'permLimitCi': s.permLimitCi,
      'mergeOnceCiButton': s.mergeOnceCiButton,
      'reactionFailed': s.reactionFailed,
      'timeUnderMinute': s.timeUnderMinute,
      'timeMinutes': s.timeMinutes,
      'timeHours': s.timeHours,
      'timeDays': s.timeDays,
      'timeRunning': s.timeRunning,
      'timeTook': s.timeTook,
      'timeAgo': s.timeAgo,
      'timeJustNow': s.timeJustNow,
      'timeIn': s.timeIn,
      'timeSoon': s.timeSoon,
      'agentWorking': s.agentWorking,
      'exchangeDecided': s.exchangeDecided,
      'exchangeFinished': s.exchangeFinished,
      'exchangeCollapse': s.exchangeCollapse,
      'exchangeCount': s.exchangeCount(0),
      'laneWorkLog': s.laneWorkLog(0),
      'bandChipPreviews': s.bandChipPreviews(0),
      'bandChipMerges': s.bandChipMerges(0),
      'bandChipCards': s.bandChipCards(0),
      'resultVersions': s.resultVersions(0, 0),
      'resultAnswered': s.resultAnswered,
      'resultAnsweredWith': s.resultAnsweredWith('x'),
      'bandMore': s.bandMore(0),
      'exchangeAttachments': s.exchangeAttachments(0),
      'exchangeLast': s.exchangeLast,
      'resultsTitle': s.resultsTitle,
      'resultsOpen': s.resultsOpen,
      'resultsSearchHint': s.resultsSearchHint,
      'resultsFilterAll': s.resultsFilterAll,
      'resultsFilterArtifact': s.resultsFilterArtifact,
      'resultsFilterReport': s.resultsFilterReport,
      'resultsFilterPr': s.resultsFilterPr,
      'resultsFilterCard': s.resultsFilterCard,
      'resultsLabelArtifact': s.resultsLabelArtifact,
      'resultsLabelReport': s.resultsLabelReport,
      'resultsLabelPr': s.resultsLabelPr,
      'resultsLabelCard': s.resultsLabelCard,
      'resultsJump': s.resultsJump,
      'resultsEmpty': s.resultsEmpty,
      'resultsNoMatch': s.resultsNoMatch,
      'resultsLoadFailed': s.resultsLoadFailed,
      'laneViewLabel': s.laneViewLabel,
      'laneViewChat': s.laneViewChat,
      'laneViewAll': s.laneViewAll,
      'laneKindDelegation': s.laneKindDelegation,
      'laneKindReport': s.laneKindReport,
      'laneKindProgress': s.laneKindProgress,
      'laneKindWake': s.laneKindWake,
      'laneKindSystem': s.laneKindSystem,
      'laneKindPost': s.laneKindPost,
      'laneKindMerge': s.laneKindMerge,
      'laneHour': s.laneHour,
      'laneLines': s.laneLines(0),
      'laneMore': s.laneMore(0),
      'lanePeriod': s.lanePeriod,
      'laneSystemAuthor': s.laneSystemAuthor,
      'laneBoundary': s.laneBoundary,
      'wakeStatusChecked': s.wakeStatusChecked,
      'wakeStatusCheckedNoTime': s.wakeStatusCheckedNoTime,
      'wakeStatusCanceled': s.wakeStatusCanceled,
      'wakeStatusFired': s.wakeStatusFired,
      'wakeStatusAgain': s.wakeStatusAgain,
      'wakeStatusPassed': s.wakeStatusPassed,
      'wakeLoopRound': s.wakeLoopRound(3, 20),
      'wakeLoopAgainAt': s.wakeLoopAgainAt,
      'wakeLoopAgain': s.wakeLoopAgain,
      'wakeLoopFiredAt': s.wakeLoopFiredAt,
      'wakeLoopCanceled': s.wakeLoopCanceled,
      'wakeLoopQuiet': s.wakeLoopQuiet,
      'wakeLoopChanged': s.wakeLoopChanged,
      'wakeLoopLast': s.wakeLoopLast,
      'stuckHead': s.stuckHead('{span}'),
      'stuckHeadAgain': s.stuckHeadAgain('{span}'),
      'stuckHeadEnded': s.stuckHeadEnded('{span}'),
      'stuckWhere': s.stuckWhere('{where}'),
      'stuckHidden': s.stuckHidden,
      'stuckQuota': s.stuckQuota,
      'stuckQuotaUntil': s.stuckQuotaUntil('{at}'),
      'stuckWait': s.stuckWait,
      'stuckWaitHint': s.stuckWaitHint,
      'stuckDetour': s.stuckDetour,
      'stuckDetourHint': s.stuckDetourHint,
      'stuckStop': s.stuckStop,
      'stuckStopHint': s.stuckStopHint,
      'stuckThread': s.stuckThread,
      'stuckEndedResolved': s.stuckEndedResolved,
      'stuckEndedOver': s.stuckEndedOver,
      'stuckResolvedLine': s.stuckResolvedLine,
      'quietWorking': s.quietWorking(null, '{span}'),
      'quietWorkingBy': s.quietWorking('{who}', '{span}'),
      'quietHidden': s.quietHidden,
      'quietCi': s.quietCi,
      'quietLast': s.quietLast('{ago}', '{text}'),
      'stuckStage.checks': s.stuckStage('checks', null),
      'stuckStage.conflict': s.stuckStage('conflict', null),
      'stuckStage.queue': s.stuckStage('queue', null),
      'stuckStage.review': s.stuckStage('review', null),
      'stuckStage.merge': s.stuckStage('merge', null),
      'stuckStage.silent': s.stuckStage('agent', 'silent'),
      'stuckStage.failed': s.stuckStage('agent', 'failed'),
      'stuckStage.quota': s.stuckStage('agent', 'quota'),
      'stuckSpan': s.stuckSpan(95),
      'askPickedBy': s.askPickedBy('{name}'),
      'loopStallHead': s.loopStallHead,
      'loopStallBody': s.loopStallBody('{handle}', 3, 5, 20),
      'loopStallCapHead': s.loopStallCapHead,
      'loopStallCapBody': s.loopStallCapBody('{handle}', 20),
      'loopStallCapContinue': s.loopStallCapContinue,
      'loopStallPrompt': s.loopStallPrompt,
      'loopStallContinue': s.loopStallContinue,
      'loopStallClose': s.loopStallClose,
      'loopStallCloseHint': s.loopStallCloseHint,
      'loopStallRedirect': s.loopStallRedirect,
      'loopStallRedirectHint': s.loopStallRedirectHint,
      'loopStallWrapUp': s.loopStallWrapUp,
      'loopStallWrapUpHint': s.loopStallWrapUpHint,
      'deviceWaitHead': s.deviceWaitHead,
      'deviceWaitStarts': s.deviceWaitStarts,
      'deviceWaitAsked': s.deviceWaitAsked,
      'deviceWaitMinutes': s.deviceWaitMinutes,
      'deviceWaitHours': s.deviceWaitHours,
      'deviceWaitDays': s.deviceWaitDays,
      'deviceWaitStarted': s.deviceWaitStarted,
      'deviceWaitMoved': s.deviceWaitMoved,
      'deviceWaitStopped': s.deviceWaitStopped,
      'deviceWaitEnded': s.deviceWaitEnded,
      'deviceWaitOwnerMoves': s.deviceWaitOwnerMoves,
      'deviceWaitFixed': s.deviceWaitFixed,
      'deviceOnlyMe': s.deviceOnlyMe,
      'deviceOn': s.deviceOn,
      'deviceOff': s.deviceOff,
      'deviceMoveElse': s.deviceMoveElse,
      'deviceStop': s.deviceStop,
      'deviceMoveTitle': s.deviceMoveTitle,
      'deviceMoveNote': s.deviceMoveNote,
      'deviceMoveStart': s.deviceMoveStart,
      'deviceNoConnection': s.deviceNoConnection,
      'deviceCannotUse': s.deviceCannotUse,
      'deviceUnknown': s.deviceUnknown,
      'deviceRetry': s.deviceRetry,
      'deviceErrStarted': s.deviceErrStarted,
      'deviceErrOver': s.deviceErrOver,
      'deviceErrOff': s.deviceErrOff,
      'deviceErrFixed': s.deviceErrFixed,
      'deviceErrFailed': s.deviceErrFailed,
      'deviceMoveLine': s.deviceMoveLine,
      'deviceMoveLineDone': s.deviceMoveLineDone,
      'deviceMoveLineCanceled': s.deviceMoveLineCanceled,
      'deviceChosen': s.deviceChosen,
      'deviceNotLinked': s.deviceNotLinked,
      'deviceEndedLine': s.deviceEndedLine,
      'deviceEndedOpen': s.deviceEndedOpen,
      'deviceWhyGone': s.deviceWhyGone,
      'deviceWhyAgentOff': s.deviceWhyAgentOff,
      'deviceWhyRequester': s.deviceWhyRequester,
      'deviceWhyClosed': s.deviceWhyClosed,
      'deviceWhyCanceled': s.deviceWhyCanceled,
      'deviceWhyUnknown': s.deviceWhyUnknown,
      'deviceWhyDevices': s.deviceWhyDevices,
      'deviceWhyStopped': s.deviceWhyStopped,
      'deviceWhyOther': s.deviceWhyOther,
      'deviceCardBody': s.deviceCardBody,
      'deviceCardPrompt': s.deviceCardPrompt,
      'deviceCardKeep': s.deviceCardKeep,
      'deviceCardKeepHint': s.deviceCardKeepHint,
      'deviceCardRelease': s.deviceCardRelease,
      'deviceCardReleaseHint': s.deviceCardReleaseHint,
      'deviceCardStop': s.deviceCardStop,
      'deviceCardStopHint': s.deviceCardStopHint,
      'deviceWaitShort': s.deviceWaitShort,
      'deviceThreadTitle': s.deviceThreadTitle,
      'deviceThreadAgent': s.deviceThreadAgent,
      'deviceThreadNone': s.deviceThreadNone,
      'deviceThreadOnly': s.deviceThreadOnly,
      'deviceThreadOnlyOn': s.deviceThreadOnlyOn,
      'deviceThreadOnlyOff': s.deviceThreadOnlyOff,
      'deviceThreadWarn': s.deviceThreadWarn,
      'deviceThreadLocked': s.deviceThreadLocked,
      'deviceThreadLockedHow': s.deviceThreadLockedHow,
      'deviceThreadUnset': s.deviceThreadUnset,
      'pastRunSummary': s.pastRunSummary,
      'pastRunExpand': s.pastRunExpand,
      'pastRunCollapse': s.pastRunCollapse,
      'agentWorked': s.agentWorked,
      'agentEnded': s.agentEnded,
      'reportTitle': s.reportTitle,
      'reportChecks': s.reportChecks,
      'reportFiles': s.reportFiles,
      'reportRemaining': s.reportRemaining,
      'reportNext': s.reportNext,
      'failureTitle': s.failureTitle,
      'failureRetryable': s.failureRetryable,
      'failureNeedsHand': s.failureNeedsHand,
      'tabChannels': s.tabChannels,
      'tabMe': s.tabMe,
      'meSettings': s.meSettings,
      'tabHome': s.tabHome,
      'tabDms': s.tabDms,
      'tabAgents': s.tabAgents,
      'agentsRunning': s.agentsRunning,
      'agentsRunningCount': s.agentsRunningCount(2, 3, 2),
      'tabAgentsWorking': s.tabAgentsWorking(2),
      'tabAgentsUnknown': s.tabAgentsUnknown,
      'agentsWaiting': s.agentsWaiting,
      'agentsWaitingCount': s.agentsWaitingCount(3),
      'agentsWakeSoon': s.agentsWakeSoon,
      'agentsUnderMinute': s.agentsUnderMinute,
      'agentsTitleLoading': s.agentsTitleLoading,
      'agentsTitleMissing': s.agentsTitleMissing,
      'agentsTitleNone': s.agentsTitleNone,
      'agentsNoThread': s.agentsNoThread,
      'agentsAll': s.agentsAll,
      'agentsNoneRunning': s.agentsNoneRunning,
      'agentsLoadFailed': s.agentsLoadFailed,
      'agentsStale': s.agentsStale,
      'elsewhereWorking': s.elsewhereWorking,
      'elsewhereBlocked': s.elsewhereBlocked,
      'elsewhereHidden': s.elsewhereHidden,
      'elsewhereOpenAria': s.elsewhereOpenAria('{name}'),
      'elsewhereMore': s.elsewhereMore('{n}'),
      'elsewhereLess': s.elsewhereLess,
      'elsewhereStuck': s.elsewhereStuck,
      'elsewhereWaiting': s.elsewhereWaiting,
      'elsewhereWaitAgent': s.elsewhereWaitAgent,
      'elsewhereWaitChecks': s.elsewhereWaitChecks,
      'elsewhereWaitChecksFailed': s.elsewhereWaitChecksFailed,
      'elsewhereWaitQueue': s.elsewhereWaitQueue,
      'elsewhereWaitMerge': s.elsewhereWaitMerge,
      'elsewhereWaitDeploy': s.elsewhereWaitDeploy,
      'elsewhereWaitDeployUnknown': s.elsewhereWaitDeployUnknown,
      'elsewhereWaitRelease': s.elsewhereWaitRelease,
      'elsewhereWaitReleaseUnknown': s.elsewhereWaitReleaseUnknown,
      'elsewhereBlockSilent': s.elsewhereBlockSilent,
      'elsewhereBlockFailed': s.elsewhereBlockFailed,
      'elsewhereBlockQuota': s.elsewhereBlockQuota,
      'elsewhereBlockChecks': s.elsewhereBlockChecks,
      'elsewhereBlockConflict': s.elsewhereBlockConflict,
      'elsewhereBlockQueue': s.elsewhereBlockQueue,
      'elsewhereBlockReview': s.elsewhereBlockReview,
      'elsewhereBlockMerge': s.elsewhereBlockMerge,
      'elsewhereBlockUnknown': s.elsewhereBlockUnknown,
      'requestedTag': s.requestedTag,
      'requestedMine': s.requestedMine,
      'requestedWorking': s.requestedWorking,
      'requestedMixed': s.requestedMixed,
      'requestedStop': s.requestedStop,
      'requestedKeep': s.requestedKeep,
      'requestedConfirmMine': s.requestedConfirmMine,
      'requestedConfirmOthers': s.requestedConfirmOthers,
      'requestedStopping': s.requestedStopping,
      'requestedLate': s.requestedLate,
      'requestedStopAgain': s.requestedStopAgain,
      'requestedStopped': s.requestedStopped,
      'requestedEnded': s.requestedEnded,
      'requestedOffline': s.requestedOffline,
      'requestedOutdated': s.requestedOutdated,
      'requestedDenied': s.requestedDenied,
      'requestedUnsent': s.requestedUnsent,
      'requestedRetry': s.requestedRetry,
      'requestedMinutes': s.requestedMinutes('{n}'),
      'requestedMore': s.requestedMore('{n}'),
      'requestedConfirmTitle': s.requestedConfirmTitle('{name}'),
      'dmsEmpty': s.dmsEmpty,
      'sectionStarred': s.sectionStarred,
      'sectionChannels': s.sectionChannels,
      'sectionMoveTitle': s.sectionMoveTitle('{channel}'),
      'sectionNew': s.sectionNew,
      'sectionRemove': s.sectionRemove,
      'sectionNameHint': s.sectionNameHint,
      'sectionCreate': s.sectionCreate,
      'sectionCancel': s.sectionCancel,
      'sectionMoveFailed': s.sectionMoveFailed,
      'sectionNameTaken': s.sectionNameTaken,
      'sectionMoved': s.sectionMoved('{channel}', '{section}'),
      'sectionStarredNote': s.sectionStarredNote,
      'sectionHasUnread': s.sectionHasUnread,
      'sectionEmpty': s.sectionEmpty,
      'cardNew': s.cardNew,
      'cardSaved': s.cardSaved,
      'messageSave': s.messageSave,
      'messageUnsave': s.messageUnsave,
      'messageSavedMark': s.messageSavedMark,
      'messageSavedMarkLong': s.messageSavedMarkLong,
      'savedAdded': s.savedAdded,
      'savedOpenList': s.savedOpenList,
      'savedRemoved': s.savedRemoved,
      'savedUndo': s.savedUndo,
      'savedSaveFailed': s.savedSaveFailed,
      'savedActionFailed': s.savedActionFailed,
      'usageTitle': s.usageTitle,
      'usageSubtitle': s.usageSubtitle(2, 1),
      'usageSubtitleLoading': s.usageSubtitleLoading,
      'usageSubtitleNotice': s.usageSubtitleNotice,
      'usageReadAt': s.usageReadAt('x'),
      'usageRefresh': s.usageRefresh,
      'usageRefreshing': s.usageRefreshing,
      'usageProgress': s.usageProgress(2, 2),
      'usageDeviceReading': s.usageDeviceReading('x'),
      'usageSomeUpdated': s.usageSomeUpdated(2, 2),
      'usageNoneUpdated': s.usageNoneUpdated,
      'usageBandAccounts': s.usageBandAccounts(2),
      'usageBandAll': s.usageBandAll('x'),
      'usageBandFailed': s.usageBandFailed('x'),
      'usageBandNoResponse': s.usageBandNoResponse('x'),
      'usageBandFrom': s.usageBandFrom('x', 'x'),
      'usageReread': s.usageReread,
      'usageNotUpdated': s.usageNotUpdated('x'),
      'usageOutdated': s.usageOutdated('x'),
      'usageFileOff': s.usageFileOff('x'),
      'usagePressNoneOnline': s.usagePressNoneOnline,
      'usagePressNoneReadable': s.usagePressNoneReadable,
      'usagePressJustRead': s.usagePressJustRead,
      'usagePressSoon': s.usagePressSoon,
      'usagePressFailed': s.usagePressFailed,
      'usageStatusAvailable': s.usageStatusAvailable,
      'usageStatusNear': s.usageStatusNear,
      'usageStatusFull': s.usageStatusFull,
      'usageStatusSignedOut': s.usageStatusSignedOut,
      'usageStatusStale': s.usageStatusStale,
      'usageStatusUnknown': s.usageStatusUnknown,
      'usageUploadOff': s.usageUploadOff,
      'usageUntil': s.usageUntil('x'),
      'usagePoolAvailable': s.usagePoolAvailable(1, 2),
      'usageDeviceOffline': s.usageDeviceOffline('x'),
      'usageOfflineBand': s.usageOfflineBand('d', 't'),
      'usageOnlyOn': s.usageOnlyOn('x'),
      'usageSameAs': s.usageSameAs('x'),
      'usageDeviceOff': s.usageDeviceOff('x'),
      'usageLimitSession': s.usageLimitSession,
      'usageLimitWeekly': s.usageLimitWeekly,
      'usageLimitModel': s.usageLimitModel('x'),
      'usageReset': s.usageReset,
      'usageResetWaiting': s.usageResetWaiting,
      'usageResetsAt': s.usageResetsAt('x'),
      'usageResetUnknown': s.usageResetUnknown,
      'usageSignInAgain': s.usageSignInAgain('x'),
      'usageNoReading': s.usageNoReading,
      'usageUpdateDevice': s.usageUpdateDevice('x'),
      'usageUploadsOnReconnect': s.usageUploadsOnReconnect('x'),
      'usageReadFailed': s.usageReadFailed('x'),
      'usageLastReadFailed': s.usageLastReadFailed('x'),
      'usageReadBy': s.usageReadBy('x'),
      'usageAccountCount': s.usageAccountCount(2),
      'usageTurnOnHint': s.usageTurnOnHint,
      'usageUnnamed': s.usageUnnamed,
      'usageYesterday': s.usageYesterday('x'),
      'usageExpand': s.usageExpand('x'),
      'usageCollapse': s.usageCollapse('x'),
      'usageEmpty': s.usageEmpty,
      'usageEmptyHint': s.usageEmptyHint,
      'usageLoadFailed': s.usageLoadFailed,
      'usageUnsupported': s.usageUnsupported,
      'usageFailSignedOut': s.usageFailSignedOut,
      'usageFailRateLimited': s.usageFailRateLimited,
      'usageFailTimeout': s.usageFailTimeout,
      'usageFailNetwork': s.usageFailNetwork,
      'usageFailUnsupported': s.usageFailUnsupported,
      'usageFailOther': s.usageFailOther,
      'usageNoticeTitle': s.usageNoticeTitle,
      'usageNoticeLead': s.usageNoticeLead,
      'usageNoticeWhat': s.usageNoticeWhat,
      'usageNoticeWhatBody': s.usageNoticeWhatBody,
      'usageNoticeWho': s.usageNoticeWho,
      'usageNoticeWhoBody': s.usageNoticeWhoBody,
      'usageNoticeDevices': s.usageNoticeDevices,
      'usageNoticeDevicesBody': s.usageNoticeDevicesBody,
      'usageNoticeDevicesOn': s.usageNoticeDevicesOn('x'),
      'usageNoticeDevicesOff': s.usageNoticeDevicesOff('x'),
      'usageNoticeOff': s.usageNoticeOff,
      'usageNoticeOffBody': s.usageNoticeOffBody,
      'usageNoticeOffWhere': s.usageNoticeOffWhere,
      'usageNoticeConfirm': s.usageNoticeConfirm,
      'usageNoticeSaving': s.usageNoticeSaving,
      'usageNoticeFailed': s.usageNoticeFailed('x'),
      'usageNoticeFailNetwork': s.usageNoticeFailNetwork,
      'usageNoticeFailServer': s.usageNoticeFailServer,
      'usageNoticeDone': s.usageNoticeDone,
      'keyUsageTitle': s.keyUsageTitle,
      'keyUsageSeparate': s.keyUsageSeparate,
      'keyUsageScope': s.keyUsageScope,
      'keyUsageRetention': s.keyUsageRetention,
      'keyUsagePeriod': s.keyUsagePeriod,
      'keyUsageDaysToday': s.keyUsageDaysToday,
      'keyUsageDaysWeek': s.keyUsageDaysWeek,
      'keyUsageDaysMonth': s.keyUsageDaysMonth,
      'keyUsageSinceToday': s.keyUsageSinceToday('x'),
      'keyUsageRange': s.keyUsageRange('x'),
      'keyUsageFirstRecord': s.keyUsageFirstRecord('x'),
      'keyUsageInput': s.keyUsageInput,
      'keyUsageOutput': s.keyUsageOutput,
      'keyUsageCacheRead': s.keyUsageCacheRead,
      'keyUsageCacheWrite': s.keyUsageCacheWrite,
      'keyUsageInputHint': s.keyUsageInputHint,
      'keyUsageTokens': s.keyUsageTokens('x'),
      'keyUsageTurns': s.keyUsageTurns(2),
      'keyUsageLastUsed': s.keyUsageLastUsed,
      'keyUsageToday': s.keyUsageToday('x'),
      'keyUsageMoreModels': s.keyUsageMoreModels(2),
      'keyUsageNone': s.keyUsageNone,
      'keyUsageMissed': s.keyUsageMissed(2),
      'keyUsageMissedNote': s.keyUsageMissedNote,
      'keyUsageOnlyMissed': s.keyUsageOnlyMissed(2),
      'keyUsageOnlyMissedNote': s.keyUsageOnlyMissedNote,
      'keyUsageUnknownModel': s.keyUsageUnknownModel,
      'keyUsageDeleted': s.keyUsageDeleted,
      'keyUsageDeletedTitle': s.keyUsageDeletedTitle('x'),
      'keyUsageDeletedTitleTime': s.keyUsageDeletedTitleTime('x', 'x'),
      'keyUsageTopModel': s.keyUsageTopModel('x', 2),
      'keyUsageDeletedNote': s.keyUsageDeletedNote,
      'keyUsageMoreDeleted': s.keyUsageMoreDeleted(2),
      'keyUsageLoading': s.keyUsageLoading,
      'keyUsageLoadFailed': s.keyUsageLoadFailed,
      'keyUsageTag': s.keyUsageTag,
      'keyUsageTitleProvider': s.keyUsageTitleProvider('x'),
      'keyUsageTitleHost': s.keyUsageTitleHost('x'),
      'keyUsageUsedBy': s.keyUsageUsedBy('x'),
      'savedTitle': s.savedTitle,
      'savedTabOpen': s.savedTabOpen,
      'savedTabDone': s.savedTabDone,
      'savedEmptyOpen': s.savedEmptyOpen,
      'savedEmptyOpenHint': s.savedEmptyOpenHint,
      'savedEmptyDone': s.savedEmptyDone,
      'savedLoadFailed': s.savedLoadFailed,
      'savedMarkDone': s.savedMarkDone,
      'savedMarkOpen': s.savedMarkOpen,
      'savedMovedDone': s.savedMovedDone,
      'savedMovedOpen': s.savedMovedOpen,
      'savedDeleted': s.savedDeleted,
      'savedUnavailable': s.savedUnavailable,
      'newDm': s.newDm,
      'newDmStart': s.newDmStart,
      'newDmFilter': s.newDmFilter,
      'newDmNoMatch': s.newDmNoMatch,
      'newMessageDmFailed': s.newMessageDmFailed,
      'unreadOnlyEmpty': s.unreadOnlyEmpty,
      'meSignedInAs': s.meSignedInAs,
      'meCommunitiesSection': s.meCommunitiesSection,
      'communityAdd': s.communityAdd,
      'communityCurrent': s.communityCurrent,
      'communityExpired': s.communityExpired,
      'communityManage': s.communityManage,
      'communitySwitcherLabel': s.communitySwitcherLabel,
      'communityOthersWaiting': s.communityOthersWaiting,
      'communityExpiredSubtitle': s.communityExpiredSubtitle,
      'communitySignOutAll': s.communitySignOutAll,
      'communitySignOutAllConfirm': s.communitySignOutAllConfirm,
      'communityCancel': s.communityCancel,
      'communitySignOutOne': s.communitySignOutOne,
      'communitySwitchTo': s.communitySwitchTo,
      'communitySwitched': s.communitySwitched,
      'communityLabel': s.communityLabel,
      'communityLabelHint': s.communityLabelHint,
      'communityAccount': s.communityAccount,
      'communityServer': s.communityServer,
      'communityVersion': s.communityVersion,
      'communityVersionUnknown': s.communityVersionUnknown,
      'communityResponseTime': s.communityResponseTime,
      'communityResponseTimeMeasuring': s.communityResponseTimeMeasuring,
      'communityResponseTimeFailed': s.communityResponseTimeFailed,
      'communityResponseTimeUnreachable': s.communityResponseTimeUnreachable,
      'communityAddSubmit': s.communityAddSubmit,
      'communityAddClose': s.communityAddClose,
      'communitySave': s.communitySave,
      'loginOtherCommunity': s.loginOtherCommunity,
      'attachmentOpen': s.attachmentOpen,
      'attachmentFailed': s.attachmentFailed,
      'attachmentGoToMessage': s.attachmentGoToMessage,
      'attachmentHtmlMeta': s.attachmentHtmlMeta('{size}'),
      'artifactVersion': s.artifactVersion,
      'artifactVersionWithPrev': s.artifactVersionWithPrev,
      'artifactLatest': s.artifactLatest,
      'artifactOpen': s.artifactOpen,
      'artifactMadeBy': s.artifactMadeBy,
      'artifactReload': s.artifactReload,
      'artifactClose': s.artifactClose,
      'artifactLoading': s.artifactLoading,
      'artifactTooLarge': s.artifactTooLarge,
      'artifactForbidden': s.artifactForbidden,
      'artifactGone': s.artifactGone,
      'artifactFailed': s.artifactFailed,
      'artifactOpenedOutside': s.artifactOpenedOutside,
      'artifactLeaveTitle': s.artifactLeaveTitle,
      'artifactLeaveBody': s.artifactLeaveBody,
      'artifactLeaveOpen': s.artifactLeaveOpen,
      'artifactLeaveCancel': s.artifactLeaveCancel,
      'askAnswered': s.askAnswered,
      'askClosed': s.askClosed,
      'askWritePlaceholder': s.askWritePlaceholder,
      'askWriteSend': s.askWriteSend,
      'askWrittenBy': s.askWrittenBy('x'),
      'askWrittenAnon': s.askWrittenAnon,
      'askWrittenSource': s.askWrittenSource,
      'askReplied': s.askReplied,
      'askSuperseded': s.askSuperseded,
      'askExpired': s.askExpired,
      'askExpiredHint': s.askExpiredHint,
      'askPickAnyway': s.askPickAnyway(0),
      'askDecline': s.askDecline,
      'askHold': s.askHold,
      'askHoldWhy': s.askHoldWhy,
      'askHoldBusy': s.askHoldBusy,
      'askHeld': s.askHeld(''),
      'askHeldBy': s.askHeldBy(''),
      'askHeldWhy': s.askHeldWhy,
      'askHoldRejected': s.askHoldRejected,
      'askHoldNotAllowed': s.askHoldNotAllowed,
      'bundleHold': s.bundleHold,
      'askToYou': s.askToYou,
      'askToAnyone': s.askToAnyone,
      'bundleRemaining': s.bundleRemaining(0, 0),
      'bundleAllDone': s.bundleAllDone(0),
      'bundleAcceptRecommended': s.bundleAcceptRecommended(0),
      'bundleAcceptNote': s.bundleAcceptNote,
      'bundleAcceptPending': s.bundleAcceptPending(0, 0),
      'bundleAcceptCancel': s.bundleAcceptCancel,
      'bundleRecommended': s.bundleRecommended,
      'bundleReplyInThread': s.bundleReplyInThread,
      'bundleDecideInThread': s.bundleDecideInThread,
      'bundleLoading': s.bundleLoading,
      'bundleUnavailable': s.bundleUnavailable,
      'bundleAnswered': s.bundleAnswered('', ''),
      'bundleReplied': s.bundleReplied(''),
      'bundleNoteBy': s.bundleNoteBy(''),
      'bundleSkipIrreversible': s.bundleSkipIrreversible,
      'bundleSkipNoRecommendation': s.bundleSkipNoRecommendation,
      'bundleSkipLink': s.bundleSkipLink,
      'bundleSkipInThread': s.bundleSkipInThread,
      'bundleSkipFailed': s.bundleSkipFailed,
      'bundleSomeone': s.bundleSomeone,
      'threadTitle': s.threadTitle,
      'threadTitleEditTooltip': s.threadTitleEditTooltip,
      'threadTitleSheetTitle': s.threadTitleSheetTitle,
      'threadTitleHelperAuto': s.threadTitleHelperAuto,
      'threadTitleHelperManual': s.threadTitleHelperManual,
      'threadTitleHelperNone': s.threadTitleHelperNone,
      'threadTitleSave': s.threadTitleSave,
      'threadTitleUseAuto': s.threadTitleUseAuto,
      'threadTitleCancel': s.threadTitleCancel,
      'threadTitleSaveFailed': s.threadTitleSaveFailed,
      'threadReplyHint': s.threadReplyHint,
      'threadRepliesZero': s.threadRepliesZero,
      'threadRepliesOne': s.threadRepliesOne,
      'threadRepliesMany': s.threadRepliesMany,
      'mentionPickerEmpty': s.mentionPickerEmpty,
      'mentionUnknown': s.mentionUnknown,
      'threadModelHarnessDefault': s.threadModelHarnessDefault,
      'threadModelSettingsModel': s.threadModelSettingsModel,
      'systemAccountUnknown': s.systemAccountUnknown,
      'systemAuthor': s.systemAuthor,
      'systemBadge': s.systemBadge,
      'systemNotice': s.systemNotice,
      'systemAboutPost': s.systemAboutPost,
      'systemAboutRequest': s.systemAboutRequest,
      'systemOpenOriginal': s.systemOpenOriginal,
      'loginTitle': s.loginTitle,
      'loginIdLabel': s.loginIdLabel,
      'loginPasswordLabel': s.loginPasswordLabel,
      'loginSubmit': s.loginSubmit,
      'loginErrorRejected': s.loginErrorRejected,
      'loginForgot': s.loginForgot,
      'pwresetGuideTitle': s.pwresetGuideTitle,
      'pwresetGuideBody': s.pwresetGuideBody,
      'pwresetGuideStep1': s.pwresetGuideStep1,
      'pwresetGuideStep2': s.pwresetGuideStep2,
      'pwresetGuideNote': s.pwresetGuideNote,
      'pwresetGuideHaveCode': s.pwresetGuideHaveCode,
      'pwresetGuideClose': s.pwresetGuideClose,
      'pwresetGuideNoAdminSummary': s.pwresetGuideNoAdminSummary,
      'pwresetGuideNoAdminBody': s.pwresetGuideNoAdminBody,
      'pwresetFormTitle': s.pwresetFormTitle,
      'pwresetFormCode': s.pwresetFormCode,
      'pwresetFormCodeHint': s.pwresetFormCodeHint,
      'pwresetFormNewPassword': s.pwresetFormNewPassword,
      'pwresetFormConfirm': s.pwresetFormConfirm,
      'pwresetFormTooShort': s.pwresetFormTooShort,
      'pwresetFormTooLong': s.pwresetFormTooLong,
      'pwresetFormMismatch': s.pwresetFormMismatch,
      'pwresetFormSubmit': s.pwresetFormSubmit,
      'pwresetFormSubmitting': s.pwresetFormSubmitting,
      'pwresetFormInvalid': s.pwresetFormInvalid,
      'pwresetFormLimited': s.pwresetFormLimited,
      'pwresetFormUnsupported': s.pwresetFormUnsupported,
      'pwresetNoticeIssuedDetail': s.pwresetNoticeIssuedDetail,
      'pwresetNoticeUsedDetail': s.pwresetNoticeUsedDetail,
      'pwresetNoticeUnknownAdmin': s.pwresetNoticeUnknownAdmin,
      'pwresetNoticeRevokedTag': s.pwresetNoticeRevokedTag,
      'pwresetNoticeAck': s.pwresetNoticeAck,
      'pwresetNoticeIssued': s.pwresetNoticeIssued('', ''),
      'pwresetNoticeUsed': s.pwresetNoticeUsed('', ''),
      'loginErrorUnreachable': s.loginErrorUnreachable,
      'signOut': s.signOut,
      'channelsTitle': s.channelsTitle,
      'channelsEmpty': s.channelsEmpty,
      'messagesEmpty': s.messagesEmpty,
      'composerHint': s.composerHint,
      'composerSend': s.composerSend,
      'stickyMentionsLabel': s.stickyMentionsLabel,
      'stickyMentionRemove': s.stickyMentionRemove,
      'autoMentionSkip': s.autoMentionSkip,
      'channelAgentTitle': s.channelAgentTitle,
      'modelDefault': s.modelDefault,
      'modelThreadSet': s.modelThreadSet,
      'modelAgentSet': s.modelAgentSet,
      'modelAgentSetUnknown': s.modelAgentSetUnknown,
      'modelAllDefault': s.modelAllDefault,
      'modelMore': s.modelMore,
      'modelEffort': s.modelEffort,
      'modelEffortDefault': s.modelEffortDefault,
      'modelAgentDefault': s.modelAgentDefault,
      'modelHarnessDefault': s.modelHarnessDefault,
      'modelCostNote': s.modelCostNote,
      'modelNextTurn': s.modelNextTurn,
      'modelLineLabel': s.modelLineLabel,
      'modelLineAny': s.modelLineAny,
      'modelLineNow': s.modelLineNow,
      'modelLineAnyNote': s.modelLineAnyNote,
      'modelLineKeeps': s.modelLineKeeps,
      'modelLineResetOnly': s.modelLineResetOnly,
      'modelLineResetKeeps': s.modelLineResetKeeps,
      'modelLineTier': s.modelLineTier,
      'modelLinePick': s.modelLinePick,
      'modelLineFirst': s.modelLineFirst,
      'modelLineOwnerOnly': s.modelLineOwnerOnly,
      'modelLineCost': s.modelLineCost,
      'modelLineFailed': s.modelLineFailed,
      'modelLineLocal': s.modelLineLocal,
      'modelReset': s.modelReset,
      'modelApply': s.modelApply,
      'modelCustom': s.modelCustom,
      'modelStale': s.modelStale,
      'modelSheetTitleThread': s.modelSheetTitleThread,
      'modelSheetTitleComposer': s.modelSheetTitleComposer,
      'modelQuickLabel': s.modelQuickLabel,
      'modelClearThread': s.modelClearThread,
      'modelStaleDetail': s.modelStaleDetail,
      'modelRepick': s.modelRepick,
      'modelSummaryAllDefault': s.modelSummaryAllDefault,
      'modelSummaryHead': s.modelSummaryHead,
      'modelSummaryDefaultCount': s.modelSummaryDefaultCount,
      'modelSummaryKinds': s.modelSummaryKinds,
      'modelSummarySheetHeader': s.modelSummarySheetHeader,
      'modelFilterSetOnly': s.modelFilterSetOnly,
      'modelFilterAll': s.modelFilterAll,
      'connectionOnline': s.connectionOnline,
      'connectionConnecting': s.connectionConnecting,
      'connectionReconnecting': s.connectionReconnecting,
      'connectionDead': s.connectionDead,
      'noticeSessionNotSaved': s.noticeSessionNotSaved,
      'agentBadge': s.agentBadge,
      'automationChip': s.automationChip,
      'automationPillExpand': s.automationPillExpand('{name}'),
      'automationPillCollapse': s.automationPillCollapse('{name}'),
      'pushPromptTitle': s.pushPromptTitle,
      'pushPromptBody': s.pushPromptBody,
      'pushPromptEnable': s.pushPromptEnable,
      'pushPromptLater': s.pushPromptLater,
      'pushSection': s.pushSection,
      'pushNotAsked': s.pushNotAsked,
      'pushTurnOn': s.pushTurnOn,
      'pushDenied': s.pushDenied,
      'pushOpenSettings': s.pushOpenSettings,
      'pushCommunityOn': s.pushCommunityOn,
      'pushCommunityOff': s.pushCommunityOff,
      'pushPreview': s.pushPreview,
      'pushPreviewHint': s.pushPreviewHint,
      'searchButton': s.searchButton,
      'searchHint': s.searchHint,
      'searchCancel': s.searchCancel,
      'searchScopeAll': s.searchScopeAll,
      'searchScopeThread': s.searchScopeThread,
      'searchStart': s.searchStart,
      'searchNoResults': s.searchNoResults,
      'searchTwoLetterHint': s.searchTwoLetterHint,
      'searchEverywhere': s.searchEverywhere,
      'searchFailed': s.searchFailed,
      'searchMoreFailed': s.searchMoreFailed,
      'searchInThread': s.searchInThread,
      'searchRecent': s.searchRecent,
      'searchRecentClear': s.searchRecentClear,
      'searchRecentRemove': s.searchRecentRemove,
      'searchShortcuts': s.searchShortcuts,
      'searchCount': s.searchCount,
      'searchCountMore': s.searchCountMore,
      'searchSort': s.searchSort,
      'searchSortRelevance': s.searchSortRelevance,
      'searchSortRelevanceHint': s.searchSortRelevanceHint,
      'searchSortRecent': s.searchSortRecent,
      'searchSortRecentHint': s.searchSortRecentHint,
      'chNew': s.chNew,
      'chCreate': s.chCreate,
      'chNameLabel': s.chNameLabel,
      'chNameRule': s.chNameRule,
      'chNameTaken': s.chNameTaken,
      'chNameBadChars': s.chNameBadChars,
      'chNameTooLong': s.chNameTooLong,
      'chVisibilityDesktopOnly': s.chVisibilityDesktopOnly,
      'chVisibility': s.chVisibility,
      'chPublic': s.chPublic,
      'chPrivate': s.chPrivate,
      'chPrivateHint': s.chPrivateHint,
      'chPublicHint': s.chPublicHint,
      'chTopicOptional': s.chTopicOptional,
      'chTopic': s.chTopic,
      'chInitialMembers': s.chInitialMembers,
      'chAddMember': s.chAddMember,
      'chRemoveChip': s.chRemoveChip('{name}'),
      'chCreateFailed': s.chCreateFailed,
      'chMembersPartial': s.chMembersPartial('{n}'),
      'chPickPeople': s.chPickPeople,
      'chPickAgents': s.chPickAgents,
      'chPickDone': s.chPickDone('{n}'),
      'chPickFilter': s.chPickFilter,
      'chPickNoMatch': s.chPickNoMatch,
      'chInfo': s.chInfo,
      'chEdit': s.chEdit,
      'chSave': s.chSave,
      'chEditTitle': s.chEditTitle,
      'chNoTopic': s.chNoTopic,
      'chArchived': s.chArchived,
      'chRepo': s.chRepo,
      'chMembersCount': s.chMembersCount('{n}'),
      'chMembersLoadFailed': s.chMembersLoadFailed,
      'chRetry': s.chRetry,
      'chArchive': s.chArchive,
      'chUnarchive': s.chUnarchive,
      'chArchiveConfirm': s.chArchiveConfirm,
      'chUnarchiveConfirm': s.chUnarchiveConfirm,
      'chLeave': s.chLeave,
      'chLeaveConfirm': s.chLeaveConfirm,
      'chLeaveLast': s.chLeaveLast,
      'chLeaveAnyway': s.chLeaveAnyway,
      'chCancel': s.chCancel,
      'chRemoveMember': s.chRemoveMember,
      'chRemoveMemberConfirm': s.chRemoveMemberConfirm('{name}'),
      'chActionFailed': s.chActionFailed,
      'chGone': s.chGone,
      'chAgentBadge': s.chAgentBadge,
      'planChip': s.planChip(1, 2),
      'planChipBlocked': s.planChipBlocked(1),
      'planChipSemantics': s.planChipSemantics(1, 2),
      'planBlockedSemantics': s.planBlockedSemantics(1),
      'planOpenHint': s.planOpenHint,
      'planTitle': s.planTitle,
      'planNext': s.planNext,
      'planBlocked': s.planBlocked,
      'planWaitingOn': s.planWaitingOn,
      'planReady': s.planReady,
      'planReadyAfter': s.planReadyAfter,
      'planOpenLinked': s.planOpenLinked,
      'planLinkedHidden': s.planLinkedHidden,
      'planStale': s.planStale,
      'planFlagged': s.planFlagged,
      'planLoadFailed': s.planLoadFailed,
      'planEditedAgo': s.planEditedAgo('{ago}'),
      'planMetaCounts': s.planMetaCounts(8, 40),
      'planFlowShow': s.planFlowShow,
      'planFlowHide': s.planFlowHide,
      'planSumDone': s.planSum('done', 1),
      'planSumActive': s.planSum('active', 1),
      'planSumBlocked': s.planSum('blocked', 1),
      'planSumMine': s.planSum('mine', 1),
      'planSumReady': s.planSum('ready', 1),
      'planSumWaiting': s.planSum('waiting', 1),
      'planSumCycle': s.planSumCycle(1, 2),
      'planGroupActive': s.planGroupActive(1),
      'planRowDone': s.planRowDone,
      'planRowMine': s.planRowMine,
      'planRowPerson': s.planRowPerson,
      'planRowWaiters': s.planRowWaiters(1),
      'planRowPr': s.planRowPr(7),
      'planRowMore': s.planRowMore(2),
      'planRowNoLink': s.planRowNoLink,
      'planManagerLabel': s.planManagerLabel,
      'planManagerNone': s.planManagerNone,
      'planManagerEdit': s.planManagerEdit,
      'planManagerFailed': s.planManagerFailed,
      'planStartButton': s.planStartButton,
      'planStartAll': s.planStartAll,
      'planStartGo': s.planStartGo,
      'planStartGoN': s.planStartGoN(2),
      'planStartStarting': s.planStartStarting,
      'planStartCancel': s.planStartCancel,
      'planAskButton': s.planAskButton,
      'planAskBar': s.planAskBar,
      'planAskTo': s.planAskTo,
      'planAskToNone': s.planAskToNone,
      'planAskReasonManager': s.planAskReasonManager,
      'planAskReasonAssignee': s.planAskReasonAssignee,
      'planAskReasonHuman': s.planAskReasonHuman,
      'planAskReasonNone': s.planAskReasonNone,
      'planAskClose': s.planAskClose,
      'planAskHint': s.planAskHint,
      'planRefDeleted': s.planRefDeleted,
      'planRefNoPlan': s.planRefNoPlan,
      'planRefHidden': s.planRefHidden,
      'planRefTitleChanged': s.planRefTitleChanged,
      'planStartBodyLabel': s.planStartBodyLabel,
      'planStartBodyLabelTo': s.planStartBodyLabelTo('{handle}'),
      'planStartRowTo': s.planStartRowTo('{handle}'),
      'planStartRefreshing': s.planStartRefreshing,
      'planStartPartial': s.planStartPartial(2, 1),
      'planStartPostFailed': s.planStartPostFailed,
      'planStartNotNotified': s.planStartNotNotified('{handles}'),
      'planStartClose': s.planStartClose,
      'planStartViaManager': s.planStartViaManager('{handle}'),
      'planStartToAssignee': s.planStartToAssignee('{handle}'),
      'planStartSelf': s.planStartSelf,
      'planStartPickTitle': s.planStartPickTitle,
      'planStartPick': s.planStartPick,
      'planStartLoading': s.planStartLoading,
      'planStartBulkTitle': s.planStartBulkTitle(2),
      'planStartBulkTurns': s.planStartBulkTurns(2),
      'planStartChanged': s.planStartChanged,
      'planStartFailed': s.planStartFailed,
      'planStartOtherHuman': s.planStartOtherHuman,
      'planStartJustStarted': s.planStartJustStarted('{who}'),
      'planStartPostLink': s.planStartPostLink,
      'planStartSkipAlready': s.planStartSkip('already_started'),
      'planStartSkipNotReady': s.planStartSkip('not_ready'),
      'planStartSkipNoAssignee': s.planStartSkip('no_assignee'),
      'planStartSkipNotInvokable': s.planStartSkip('not_invokable'),
      'planStartSkipGone': s.planStartSkip('unknown_item'),
      'planStartManagerOff': s.planStartManagerSkip('manager_off'),
      'planStartManagerNoAccess': s.planStartManagerSkip('manager_no_access'),
      'planStartManagerNotInvokable': s.planStartManagerSkip('manager_not_invokable'),
      'planWhyToggle': s.planWhyToggle,
      'planWhyCollapse': s.planWhyCollapse,
      'planWhyTitle': s.planWhyTitle,
      'planWhyDep': s.planWhyDep,
      'planWhyCard': s.planWhyCard,
      'planWhyMessage': s.planWhyMessage,
      'planWhyPr': s.planWhyPr,
      'planWhyWorkitem': s.planWhyWorkitem,
      'planWhyGoto': s.planWhyGoto,
      'planWhyNone': s.planWhyNone,
      'planPillMine': s.planPillMine('{title}', 2),
      'planPillActive': s.planPillActive('{title}', 1, 2, 3),
      'planPillDone': s.planPillDone('{title}'),
      'planPillBlocked': s.planPillBlocked('{title}', 1, 2),
      'planPillWaiting': s.planPillWaiting('{title}'),
      'planPillWaitingCount': s.planPillWaitingCount('{title}', 1, 2),
      'planPillCount': s.planPillCount('{title}', 1, 2),
      'planStateBlocked': s.planStateBlocked,
      'planStateActive': s.planStateActive,
      'planStateDone': s.planStateDone,
      'planStateWaiting': s.planStateWaiting,
      'planStateReady': s.planStateReady,
      'planStateHidden': s.planStateHidden,
      'planSumAttn': s.planSumAttn(1),
      'planChipAttn': s.planChipAttn(1),
      'planAttnSemantics': s.planAttnSemantics(1),
      for (final shape in const ['idle', 'startable', 'no_assignee', 'human_no_card', 'blocked_no_reason', 'review_due']) ...{
        'planDisposeTag.$shape': s.planDisposeTag(shape),
        'planDisposeTitle.$shape': s.planDisposeTitle(shape),
        'planDisposeFix.$shape': s.planDisposeFix(shape),
      },
      'planDisposeReviewDueAt': s.planDisposeReviewDueAt('{at}'),
      'planDisposeNone': s.planDisposeNone,
      for (final key in const ['delegation', 'turn', 'card', 'watch', 'dep']) ...{
        'planDisposeSignal.$key': s.planDisposeSignal(key),
        'planDisposeSignalShort.$key': s.planDisposeSignalShort(key),
      },
      'planDisposeSince': s.planDisposeSince(const Duration(hours: 7)),
      'planDisposeJudged': s.planDisposeJudged('{since}'),
      'planStallWoke': s.planStallWoke('{at}', '{who}'),
      'planStallWakeHead': s.planStallWakeHead('{manager}', 6),
      'planStallWakeStep': s.planStallWakeStep('{id}', '{title}', '{who}', '{since}'),
      'planStallWakeStepNoWho': s.planStallWakeStep('{id}', '{title}', null, '{since}'),
      'planStallWakeMore': s.planStallWakeMore(3),
      'planStallWakeTail': s.planStallWakeTail,
      'cardGradeAgent': s.cardGradeAgent,
      'cardGradeChoice': s.cardGradeChoice,
      'cardGradeGrant': s.cardGradeGrant,
      'cardSealHeader': s.cardSealHeader,
      'cardCaptionAgent': s.cardCaptionAgent('a'),
      'cardCaptionChoice': s.cardCaptionChoice,
      'cardCaptionGrant': s.cardCaptionGrant('o'),
      'cardGrantApprove': s.cardGrantApprove,
      'cardGrantDecline': s.cardGrantDecline,
      'cardGrantReapprove': s.cardGrantReapprove,
      'cardGrantSevenDays': s.cardGrantSevenDays,
      'cardGrantApproveOnce': s.cardGrantApproveOnce,
      'cardGrantErrMandateUnavailable': s.cardGrantErrMandateUnavailable,
      'cardGrantErrMandateLineFailed': s.cardGrantErrMandateLineFailed,
      'cardGrantErrNotOnce': s.cardGrantErrNotOnce,
      'cardGrantErrOther': s.cardGrantErrOther('x_code'),
      'cardHintChatOnce': s.cardHintChatOnce,
      'cardHintMandateEnded': s.cardHintMandateEnded,
      'cardHintThreadClosed': s.cardHintThreadClosed,
      'cardGrantedOnce': s.cardGrantedOnce,
      'mergeCardRequest': s.mergeCardRequest('@a'),
      'mergeCardReason': s.mergeCardReason('r'),
      'mergeCardFailedChecks': s.mergeCardFailedChecks('c'),
      'mergeCardCiTarget': s.mergeCardCiTarget('o/r', '1', 'h'),
      'mergeCardTarget': s.mergeCardTarget('o/r'),
      'mergeCardExpiry': s.mergeCardExpiry(DateTime(2026, 12, 25, 23)),
      'mergeCardPrompt': s.mergeCardPrompt,
      'mergeCardPromptCi': s.mergeCardPromptCi,
      for (final c in const ['cause_not_human', 'ci_not_green', 'no_mandate_line', 'not_granted']) 'mergeCardBlocked.$c': s.mergeCardBlocked(c, '1'),
      'cardViaChat': s.cardViaChat('10:00'),
      'cardAccountPick': s.cardAccountPick,
      'cardAccountNone': s.cardAccountNone,
      'cardGrantApproveTurn': s.cardGrantApproveTurn,
      'cardChoiceHint': s.cardChoiceHint,
      'cardMyTurn': s.cardMyTurn,
      'cardAnswered': s.cardAnswered('l', '10:00'),
      'cardAnsweredBy': s.cardAnsweredBy('l', '10:00', 'w'),
      'cardTextSend': s.cardTextSend,
      'cardReply': s.cardReply,
      'cardBundleRow': s.cardBundleRow(2),
      'cardScopeRepo': s.cardScopeField('repo'),
      'cardScopeExpires': s.cardScopeField('expires'),
      'cardPressFailed': s.cardPressFailed,
      'a2uiValuesHint': s.a2uiValuesHint,
      'a2uiTimeOutOfRange': s.a2uiTimeOutOfRange('{min}', '{max}'),
      'ownerAskTitleSecret': s.ownerAskTitleSecret('a', 'o'),
      'ownerAskTitleApi': s.ownerAskTitleApi('a'),
      'ownerAskOwnerTitleSecret': s.ownerAskOwnerTitleSecret('a'),
      'ownerAskOwnerTitleApi': s.ownerAskOwnerTitleApi('a'),
      'ownerAskCaption': s.ownerAskCaption('o'),
      'ownerAskWaiting': s.ownerAskWaiting('o'),
      'ownerAskAskedBy': s.ownerAskAskedBy,
      'permApproveWeek': s.permApproveWeek,
      'permAskerYou': s.permAskerYou,
      'permAskerOwner': s.permAskerOwner,
      'permAskerOther': s.permAskerOther,
      'permAskerUnknown': s.permAskerUnknown,
      'permAskerUnseen': s.permAskerUnseen,
      'permUnreadHead': s.permUnreadHead,
      'permUnreadWhy': s.permUnreadWhy,
      'permFilesUncheckedHead': s.permFilesUncheckedHead,
      'permFilesUncheckedWhy': s.permFilesUncheckedWhy,
      'permSomeFilesUncheckedHead': s.permSomeFilesUncheckedHead,
      'permSomeFilesUncheckedWhy': s.permSomeFilesUncheckedWhy,
      'permChartUncheckedHead': s.permChartUncheckedHead,
      'permChartUncheckedWhy': s.permChartUncheckedWhy,
      'permSomeChartUncheckedHead': s.permSomeChartUncheckedHead,
      'permSomeChartUncheckedWhy': s.permSomeChartUncheckedWhy,
      'permWeekHead': s.permWeekHead,
      'permWeekRunsFileCode': s.permWeekRunsFileCode,
      'permWeekScopeAnyone': s.permWeekScopeAnyone,
      'permPlaceHead': s.permPlaceHead,
      'permPlaceRepo': s.permPlaceRepo,
      'permPlacePath': s.permPlacePath,
      'permPlaceTop': s.permPlaceTop,
      'permPlaceRepoUnknown': s.permPlaceRepoUnknown,
      'permPlaceBranchHead': s.permPlaceBranchHead,
      'permPlaceBranchWhy': s.permPlaceBranchWhy,
      'permPlaceCodeHead': s.permPlaceCodeHead,
      'permPlaceCodeWhy': s.permPlaceCodeWhy,
      'permUntilThisRun': s.permUntilThisRun,
      'permUntilWeek': s.permUntilWeek,
      'permNoWeekHead': s.permNoWeekHead,
      'ownerAskSecret': s.ownerAskSecret,
      'ownerAskConnection': s.ownerAskConnection,
      'ownerAskAddress': s.ownerAskAddress,
      'ownerAskLimit': s.ownerAskLimit,
      'ownerAskLimitOnce': s.ownerAskLimitOnce,
      'ownerAskPrivateSecret': s.ownerAskPrivateSecret,
      'ownerAskPrivateApi': s.ownerAskPrivateApi,
      'ownerAskLockedSecret': s.ownerAskLockedSecret,
      'ownerAskLockedApi': s.ownerAskLockedApi,
      'ownerAskLoadFailedSecret': s.ownerAskLoadFailedSecret,
      'ownerAskLoadFailedApi': s.ownerAskLoadFailedApi,
      'ownerAskWhyServer': s.ownerAskWhyServer,
      'ownerAskWhyUnknown': s.ownerAskWhyUnknown('c'),
      'ownerAskChangedHands': s.ownerAskChangedHands,
      'ownerAskContentChanged': s.ownerAskContentChanged,
      'ownerAskSendFailed': s.ownerAskSendFailed('w'),
      'ownerAskWarnSecret': s.ownerAskWarnSecret,
      'ownerAskHidden': s.ownerAskHidden(2),
      'ownerAskUnnamed': s.ownerAskUnnamed,
      'ownerAskAllow': s.ownerAskAllow,
      'ownerAskDeny': s.ownerAskDeny,
      'ownerAskAllowed': s.ownerAskAllowed('w', 't', 'u'),
      'ownerAskAllowedUsed': s.ownerAskAllowedUsed('w', 't'),
      'ownerAskUsedSecret': s.ownerAskUsedSecret('t'),
      'ownerAskUsedApi': s.ownerAskUsedApi('t'),
      'ownerAskDeniedSecret': s.ownerAskDeniedSecret('w', 't'),
      'ownerAskDeniedApi': s.ownerAskDeniedApi('w', 't'),
      'ownerAskExpired': s.ownerAskExpired,
      'ownerAskRanOut': s.ownerAskRanOut,
      'useHeading': s.useHeading,
      'useListFailed': s.useListFailed,
      'useListFailedHint': s.useListFailedHint,
      'useKeep': s.useKeep,
      'useClose': s.useClose,
      'useOwnerOnlyHead': s.useOwnerOnlyHead,
      'useOwnerOnlyHow': s.useOwnerOnlyHow('owner', 'who', 'agent'),
      'useStage1': s.useStage1,
      'useStage2': s.useStage2,
      'useStage3': s.useStage3,
      'useNone': s.useNone,
      'useKindPerson': s.useKindPerson,
      'useKindGroup': s.useKindGroup,
      'useSubjectChannelMembers': s.useSubjectChannelMembers,
      'useSubjectAnyone': s.useSubjectAnyone,
      'useSubjectSomeone': s.useSubjectSomeone,
      'useSubjectSomeGroup': s.useSubjectSomeGroup,
      'usePlaceAll': s.usePlaceAll,
      'usePlaceHidden': s.usePlaceHidden,
      'usePlaceOnlyIn': s.usePlaceOnlyIn('place'),
      'useUntil': s.useUntil('day'),
      'useNoExpiry': s.useNoExpiry,
      'useBelowGroup': s.useBelowGroup('group'),
      'useItemSecret': s.useItemSecret('name'),
      'useItemApi': s.useItemApi('name'),
      'useItemMemory': s.useItemMemory,
      'useItemMcp': s.useItemMcp('name'),
      'useItemNone': s.useItemNone,
      'useItemWideNone': s.useItemWideNone,
      'useOnlyMe': s.useOnlyMe,
      'useOnlyOwner': s.useOnlyOwner('owner'),
      'useOnlyMeHint': s.useOnlyMeHint,
      'useFailOff': s.useFailOff,
      'useRevokeTitle': s.useRevokeTitle('who'),
      'useRevokeTitleExpired': s.useRevokeTitleExpired('who'),
      'useRevokeChangedTitle': s.useRevokeChangedTitle('who'),
      'useRevokeRefusedTitle': s.useRevokeRefusedTitle('who'),
      'useRevokeChangedHead': s.useRevokeChangedHead,
      'useRevokeUnknownAdmin': s.useRevokeUnknownAdmin('owner'),
      'useRevokeRevives': s.useRevokeRevives,
      'useRevokeHigh': s.useRevokeHigh,
      'useRevokeDo': s.useRevokeDo,
      'useRevokeDoOne': s.useRevokeDoOne('who'),
      'useRevokeDoRemains': s.useRevokeDoRemains('stage'),
      'useRevokeDoRevive': s.useRevokeDoRevive('stage'),
      'useRevokeDoRise': s.useRevokeDoRise('stage'),
      'useRevokeBlind': s.useRevokeBlind,
      'useRevokeRecheck': s.useRevokeRecheck,
      'useRevokeAgain': s.useRevokeAgain,
      'useRevokeFailed': s.useRevokeFailed('who'),
      'useRevokeBusy': s.useRevokeBusy('who'),
      'useRevokeUnsure': s.useRevokeUnsure,
      'useStageShort': s.useStageShort('n'),
      'useLockFirst': s.useLockFirst('what'),
      'useLockFirstGroup': s.useLockFirstGroup('what'),
      'useGrowStage': s.useGrowStage('stage'),
      'useGrowStageItems': s.useGrowStageItems('stage', 'items'),
      'useGrowItems': s.useGrowItems('items'),
      'useGrowItemsPaused': s.useGrowItemsPaused('items'),
      'useGrowExpiryNone': s.useGrowExpiryNone,
      'useGrowExpiryLater': s.useGrowExpiryLater,
      'useRevokeHead': s.useRevokeHead('what'),
      'useRevokeHeadNow': s.useRevokeHeadNow('what'),
      'useRevokeRemains': s.useRevokeRemains('stage'),
      'useRevokeRemainsWider': s.useRevokeRemainsWider('stage'),
      'useRevokeUnknownHead': s.useRevokeUnknownHead,
      'useRevokeUnknownOwner': s.useRevokeUnknownOwner,
      'useRevokeOpenedNow': s.useRevokeOpenedNow('place'),
      'useRevokeAskAgain': s.useRevokeAskAgain,
      'useRevokeBackTo': s.useRevokeBackTo('stage'),
      'useRevokeRefusedOwner': s.useRevokeRefusedOwner,
      'useRevokeDoItems': s.useRevokeDoItems('kind'),
      'useRevokeDoExpiryNone': s.useRevokeDoExpiryNone,
      'useRevokeDoExpiryLater': s.useRevokeDoExpiryLater,
      'useRevokeDoMoreItems': s.useRevokeDoMoreItems('kind'),
      'useRevokeDoMoreExpiry': s.useRevokeDoMoreExpiry,
      'useItemKindSecret': s.useItemKindSecret,
      'useItemKindApi': s.useItemKindApi,
      'useItemKindMemory': s.useItemKindMemory,
      'useItemKindMcp': s.useItemKindMcp,
      'useItemKindMixed': s.useItemKindMixed,
      'useChangeStage': s.useChangeStage,
      'useChangeItems': s.useChangeItems,
      'useChangeExpiry': s.useChangeExpiry,
      'useChangeSame': s.useChangeSame,
      'useChangeUp': s.useChangeUp,
      'useChangeDown': s.useChangeDown,
      'useChangeItemsUp': s.useChangeItemsUp,
      'useChangeItemsDown': s.useChangeItemsDown,
      'useChangeItemsOff': s.useChangeItemsOff,
      'useChangeExpiryUp': s.useChangeExpiryUp,
      'useChangeExpiryNew': s.useChangeExpiryNew,
      'useChangeExpiryDown': s.useChangeExpiryDown,
      'useChangeNone': s.useChangeNone,
      'useChangeCount': s.useChangeCount('n'),
      'useChangeEnded': s.useChangeEnded('day'),
      'useChangePaused': s.useChangePaused('item'),
      'useChangeNothing': s.useChangeNothing,
      'useWhyNone': s.useWhyNone,
      'useWhyPerson': s.useWhyPerson,
      'useWhyGroup': s.useWhyGroup('group'),
      'useWhyGroupAgain': s.useWhyGroupAgain('group'),
      'useWhyChannelMembers': s.useWhyChannelMembers,
      'useWhyAnyone': s.useWhyAnyone,
      'useDoneRevoked': s.useDoneRevoked('who'),
      'useDoneStopping': s.useDoneStopping('who', 'n'),
      'useDoneLost': s.useDoneLost('who', 'n', 'device'),
      'agentTurnsByName': s.agentTurnsByName('name'),
      'agentTurnsByTwo': s.agentTurnsByTwo('a', 'b'),
      'agentTurnsByMeAnd': s.agentTurnsByMeAnd('name'),
      'agentTurnsByMany': s.agentTurnsByMany('name', 'n'),
      'agentTurnsByMeAndMany': s.agentTurnsByMeAndMany('n'),
      'agentTurnsBySomeone': s.agentTurnsBySomeone,
      'agentTurnsByUnknown': s.agentTurnsByUnknown,
      'toolAllowHeading': s.toolAllowHeading,
      'toolAllowForMine': s.toolAllowForMine,
      'toolAllowForOther': s.toolAllowForOther('name'),
      'toolAllowForUnknown': s.toolAllowForUnknown,
      'toolAllowForHidden': s.toolAllowForHidden,
      'toolAllowRevokeHiddenTitle': s.toolAllowRevokeHiddenTitle,
      'toolAllowRevokeTitle': s.toolAllowRevokeTitle('rule'),
      'toolAllowRevokeDetail': s.toolAllowRevokeDetail('handle'),
      'toolAllowUnknownChannel': s.toolAllowUnknownChannel,
      'useTitle': s.useTitle('agent'),
      'useOpenAria': s.useOpenAria('agent'),
      'useNoteMine': s.useNoteMine,
      'useNoteOwner': s.useNoteOwner('owner'),
      'useDesktopOnly': s.useDesktopOnly,
      'useEditDesktop': s.useEditDesktop,
      'useItemCount': s.useItemCount('n'),
      'useItemCountNone': s.useItemCountNone,
      'useDaysLeft': s.useDaysLeft('n'),
      'useEnded': s.useEnded,
      'useEndedOn': s.useEndedOn('day'),
      'useEndedThen': s.useEndedThen('stage'),
      'useEndedThenGroup': s.useEndedThenGroup('stage'),
      'useRevokeThis': s.useRevokeThis,
      'useLabelItems': s.useLabelItems,
      'useLabelWhere': s.useLabelWhere,
      'useLabelUntil': s.useLabelUntil,
      'useLabelBy': s.useLabelBy,
      'useLabelFor': s.useLabelFor,
      'useLockedGrows': s.useLockedGrows,
      'useLowerDesktop': s.useLowerDesktop,
      'useStopsSoon': s.useStopsSoon,
      'useRevoking': s.useRevoking,
      'useGone': s.useGone,
      'useRecheckFailed': s.useRecheckFailed,
      'toolAllowPhoneTitle': s.toolAllowPhoneTitle('agent'),
      'toolAllowPhoneBy': s.toolAllowPhoneBy('name', 'day'),
      'toolAllowLoadFailed': s.toolAllowLoadFailed,
      'toolAllowEmpty': s.toolAllowEmpty,
      'toolAllowRevokeFailed': s.toolAllowRevokeFailed,
      'toolAllowRevokeUnsure': s.toolAllowRevokeUnsure,
      'toolAllowRevoked': s.toolAllowRevoked,
      'useDay': s.useDay(1, 20),
      'settingAskTitle': s.settingAskTitle('a'),
      'settingAskTitleDelete': s.settingAskTitleDelete('a', 'n'),
      'settingAskCaption': s.settingAskCaption('o'),
      'settingAskWaiting': s.settingAskWaiting('o'),
      'settingAskChangedHands': s.settingAskChangedHands,
      'settingAskLoading': s.settingAskLoading,
      'settingAskLoadFailed': s.settingAskLoadFailed,
      'settingAskLocked': s.settingAskLocked,
      'settingAskWhyLabel': s.settingAskWhyLabel,
      'settingAskWhyDelete': s.settingAskWhyDelete,
      'settingAskWhySelfChange': s.settingAskWhySelfChange,
      'settingAskWhyOtherDelegate': s.settingAskWhyOtherDelegate,
      'settingAskWhyPoolCrosses': s.settingAskWhyPoolCrosses,
      'settingAskWhyModelCrosses': s.settingAskWhyModelCrosses,
      'settingAskWhyAdminAgent': s.settingAskWhyAdminAgent,
      'settingAskWhyNotAsked': s.settingAskWhyNotAsked,
      'settingAskWhyOthersSpoke': s.settingAskWhyOthersSpoke,
      'settingAskActionAgentCreated': s.settingAskActionAgentCreated,
      'settingAskActionAgentUpdated': s.settingAskActionAgentUpdated,
      'settingAskActionAgentDeleted': s.settingAskActionAgentDeleted,
      'settingAskFieldHandle': s.settingAskFieldHandle,
      'settingAskFieldDisplayName': s.settingAskFieldDisplayName,
      'settingAskFieldInstructions': s.settingAskFieldInstructions,
      'settingAskFieldModel': s.settingAskFieldModel,
      'settingAskEmpty': s.settingAskEmpty,
      'settingAskTo': s.settingAskTo,
      'settingAskWithheld': s.settingAskWithheld,
      'settingAskUnknownChannel': s.settingAskUnknownChannel,
      'settingAskSameLines': s.settingAskSameLines(1),
      'settingAskDiffCount': s.settingAskDiffCount(3, 2, 1),
      'settingAskDiffNew': s.settingAskDiffNew(1),
      'settingAskIrreversible': s.settingAskIrreversible,
      'settingAskLossMemories': s.settingAskLossMemories,
      'settingAskLossTokens': s.settingAskLossTokens,
      'settingAskLossSecretGrants': s.settingAskLossSecretGrants,
      'settingAskLossReservations': s.settingAskLossReservations,
      'settingAskLossAutomations': s.settingAskLossAutomations,
      'settingAskCount': s.settingAskCount(1),
      'settingAskUnknown': s.settingAskUnknown,
      'settingAskOthersAutomations': s.settingAskOthersAutomations(1),
      'settingAskAutomationNote': s.settingAskAutomationNote,
      'settingAskDeleteNote': s.settingAskDeleteNote,
      'settingAskPauses': s.settingAskPauses(1),
      'settingAskApprove': s.settingAskApprove,
      'settingAskApproveDelete': s.settingAskApproveDelete,
      'settingAskDeny': s.settingAskDeny,
      'settingAskSending': s.settingAskSending,
      'settingAskContentChanged': s.settingAskContentChanged,
      'settingAskSendFailed': s.settingAskSendFailed('w'),
      'settingAskSendUnsure': s.settingAskSendUnsure('w'),
      'settingAskFailOffline': s.settingAskFailOffline,
      'settingAskFailServer': s.settingAskFailServer,
      'settingAskFailOff': s.settingAskFailOff,
      'settingAskFailUnknown': s.settingAskFailUnknown('c'),
      'settingAskApproved': s.settingAskApproved('w', 't'),
      'settingAskApprovedDelete': s.settingAskApprovedDelete('w', 't'),
      'settingAskDenied': s.settingAskDenied('w', 't'),
      'settingAskExpired': s.settingAskExpired,
      'settingAskClosedChanged': s.settingAskClosedChanged,
      'settingAskClosedRevoked': s.settingAskClosedRevoked,
      'settingAskFieldChannels': s.settingAskFieldChannels,
      'settingAskFieldPool': s.settingAskFieldPool,
      'settingAskTitleDeleteAutomation': s.settingAskTitleDeleteAutomation('a', 'n'),
      'settingAskActionAutomationCreated': s.settingAskActionAutomationCreated,
      'settingAskActionAutomationUpdated': s.settingAskActionAutomationUpdated,
      'settingAskActionAutomationDeleted': s.settingAskActionAutomationDeleted,
      'settingAskFieldName': s.settingAskFieldName,
      'settingAskFieldBody': s.settingAskFieldBody,
      'settingAskFieldTrigger': s.settingAskFieldTrigger,
      'settingAskFieldChannelId': s.settingAskFieldChannelId,
      'settingAskFieldDebounceSec': s.settingAskFieldDebounceSec,
      'settingAskFieldEnabled': s.settingAskFieldEnabled,
      'settingAskOn': s.settingAskOn,
      'settingAskOff': s.settingAskOff,
      'settingAskSpeaksAsMe': s.settingAskSpeaksAsMe,
      'settingAskAutomationDeleteNote': s.settingAskAutomationDeleteNote,
      'settingAskTitleDeleteSkill': s.settingAskTitleDeleteSkill('a', 'n'),
      'settingAskWhySkillTools': s.settingAskWhySkillTools,
      'settingAskWhySkillFlagged': s.settingAskWhySkillFlagged,
      'settingAskActionSkillCreated': s.settingAskActionSkillCreated,
      'settingAskActionSkillUpdated': s.settingAskActionSkillUpdated,
      'settingAskActionSkillDeleted': s.settingAskActionSkillDeleted,
      'settingAskFieldSkillBody': s.settingAskFieldSkillBody,
      'settingAskConfirmsSkill': s.settingAskConfirmsSkill,
      'settingAskSkillDeleteNote': s.settingAskSkillDeleteNote,
      'automationTriggerDaily': s.automationTriggerDaily('a'),
      'automationTriggerWeekly': s.automationTriggerWeekly('d', 'a'),
      'automationTriggerMonthly': s.automationTriggerMonthly(1, 'a'),
      'automationTriggerWebhook': s.automationTriggerWebhook,
      'automationTriggerFailure': s.automationTriggerFailure(1),
      'automationEventPush': s.automationEventPush,
      'automationEventPrMerged': s.automationEventPrMerged,
      'automationEventRelease': s.automationEventRelease,
      'automationEventWorkflow': s.automationEventWorkflow,
      'automationChangeAdded': s.automationChangeAdded,
      'automationChangeModified': s.automationChangeModified,
      'automationChangeRemoved': s.automationChangeRemoved,
      'timeZoneOf': s.timeZoneOf('c'),
      'automationWeekdays': s.automationWeekdays.join(' '),
      'timeZoneCities': s.timeZoneCities.values.join(' '),
      'settingAskNow': s.settingAskNow,
      'settingAskNext': s.settingAskNext,
      'settingAskSideCompany': s.settingAskSideCompany,
      'settingAskSidePersonal': s.settingAskSidePersonal,
      'settingAskSideNone': s.settingAskSideNone,
      'settingAskSideUnknown': s.settingAskSideUnknown,
      'settingAskAnyDevice': s.settingAskAnyDevice,
      'settingAskActionChannelMemberAdded': s.settingAskActionChannelMemberAdded,
      'settingAskActionChannelMemberRemoved': s.settingAskActionChannelMemberRemoved,
    };
