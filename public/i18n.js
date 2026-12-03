/* QMS i18n (en / ko) */
(function () {
  'use strict';
  var DICT = {
    en: {
      app_title: 'Queue Token', admin_title: 'Queue Admin', lang_select: 'Language',
      lang_en: 'English', lang_ko: '한국어',
      reconnecting: 'Connection lost. Reconnecting…', connecting: 'Connecting…',
      live: 'LIVE', offline_badge: 'OFFLINE',
      pick_title: 'Select your service', pick_sub: 'Choose one to get your queue number.',
      country_SGP: 'Visa for Singapore', country_LBR: 'Liberia Passport', country_UAE: 'UAE Attestation', country_KOR: 'Korean Consular Service', btn_try_again: 'Take a number',
      ticket_label: 'Your token number', ahead_label: 'Ahead of you', ahead_unit: 'people',
      eta_label: 'Estimated wait', eta_prefix: '~', eta_unit: 'min',
      eta_note: 'Based on past averages. For reference only.',
      live_status: 'Live status', upd_now: 'Updated just now', upd_s: 'Updated {n}s ago', upd_m: 'Updated {n} min ago',
      step_received: 'Received', step_waiting: 'Waiting', step_next: 'Up next', step_done: 'Done',
      progress_label: 'Queue progress',
      hint_waiting: "Stay nearby. We'll alert you when it's almost your turn.",
      called_title: "It's your turn!", called_go: 'Your token has been called, please proceed to {c}.', called_counter: '{c}',
      moving_to_counter: 'Please proceed to {c}', btn_confirm: 'Confirm',
      held_title: 'Your number is on hold', held_sub: 'Staff is currently checking. To proceed without waiting, please press the button below.',
      btn_im_back: "I'm back", returned_text: 'Thank you. Please wait, you will be called again shortly.',
      away_title: "You've stepped away", away_sub: 'Press the button below when you return.',
      btn_im_back_away: "I'm back",
      done_text: 'Your service is complete. Thank you!', cancelled_text: 'Your token was cancelled.', done_next_title: 'Please check the ticket number given by our staff for the next service.',
      btn_new_number: 'Take a new number',
      ios_note: "iPhone may not ring or vibrate. Please keep this screen on and check it from time to time.",
      btn_notify: 'Set notifications', notify_sub: 'Popup alert when you are called',
      notify_on: 'Notifications on', notify_on_sub: 'Tap to send a test',
      btn_step_away: 'Step away', btn_cancel_ticket: 'Cancel token',
      cancel_title: 'Cancel your token?', cancel_text: 'You will lose your place in line.',
      btn_keep: 'Keep my place', btn_cancel_yes: 'Yes, cancel',
      support_title: 'Customer support', btn_call_support: 'Call',
      notif_title: "Get notified when it's your turn",
      notif_text: 'Allow notifications and a popup will appear when you are called. Keep this page open in your browser.',
      notif_allow: 'Allow notifications', notif_later: 'Not now', notif_close: 'Close',
      notif_on_title: 'Notifications are on', notif_on_text: 'You will see a popup when you are called.',
      notif_test: 'Send test', notif_test_title: 'Test notification', notif_test_body: 'Notifications are working.',
      notif_denied_title: 'Notifications are blocked',
      notif_denied_text: 'Allow notifications in your browser or site settings, then reload this page.',
      notif_unsupported_title: 'Not supported',
      notif_unsupported_text: 'This browser does not support notifications. On iPhone, add this page to your Home Screen first.',
      notif_called_title: "It's your turn!", notif_called_body: 'Please go to Counter {c} now.',
      notif_soon_title: 'Almost your turn', notif_soon_body: 'You are next. Please stay nearby.',
      session_expired: 'Your number is no longer valid. Please take a new number.',
      qr_expired: "This QR code has expired. Please scan today's QR code again.",
      scan_required: 'Please scan the QR code at the entrance to get a number.',
      rate_limited: 'Too many requests. Please wait a moment and try again.',
      invalid_request: 'Something went wrong. Please try again.',
      login_title: 'Counter login', counter_label: 'Counter', password_label: 'Password', btn_login: 'Log in',
      logout: 'Log out', login_failed: 'Wrong password.', admin_session_expired: 'Your login has expired. Please log in again.',
      counter_n: 'Counter {n}', counter_switch_label: 'Change counter', counter_overview: 'Counter overview',
      counter_status_serving: 'Serving', counter_status_idle: 'No customer being served',
      th_received: 'Received', th_waited: 'Waited / Serving', served_label: 'Serving', th_status: 'Status', btn_next: 'Call next', btn_call: 'Call', btn_call_again: 'Call again', btn_hold: 'Hold', btn_done: 'Finish', btn_cancel: 'Cancel',
      btn_return: 'Return to queue', btn_reject: 'Reject', reject_confirm: 'Reject {n}? This cannot be undone.', btn_force_close: 'Force close', force_close_confirm_off: 'This customer is disconnected. Remove them from the queue?', force_close_confirm: 'Force close the current customer?',
      undo_close: 'Undo', undo_success: 'Restored {n}',
      section_service: 'In service', section_waiting: 'Waiting', section_hold: 'On hold', history_list: 'History',
      empty_service: 'No one is being served.', empty_waiting: 'No one is waiting.', empty_hold: 'No one is on hold.', empty_history: 'No completed records yet.',
      status_WAITING: 'Waiting', status_CALLED: 'Called', status_HELD: 'On hold', status_RETURNED: 'Returned', status_DONE: 'Done', status_AWAY: 'Away', status_CANCELLED: 'Cancelled', status_REJECT: 'Reject', rejected_text: 'Your ticket was rejected.',
      offline: 'Offline', waited: 'Waited',
      toast_arrived: '{n} has arrived', toast_returned: '{n} is back', toast_cancelled: '{n} cancelled',
      err_not_logged_in: 'Please log in first.', err_counter_busy: 'This counter is already serving someone. Finish or hold first.', busy_notice: 'Now serving {n}. Press Finish or Hold before calling the next number.',
      err_counter_busy_session: 'This counter is in use on another device.',
      err_no_waiting: 'No one is waiting.', err_not_found: 'Customer not found.', err_wrong_counter: 'This customer is being served at another counter.',
      err_bad_state: "This action is not available for the customer's current status.",
      counter_busy: 'This counter is already in use by another session. Force login?',
      force_logout: 'You were logged out because another session started using this counter.',
      checklist_title: 'Checklist',
      reservation_check: 'Appointment Letter',
      checklist: 'Checklist',
      additional_docs: 'Additional doc scanning',
      extra_service: 'Additional Service - e.g. Priority',
      counter_name: '{name}',
      docs_no_submit: 'If you have no additional documents to submit, you may skip filling out the generated form.',
      yes: 'Yes', no: 'No', no_check: 'Nothing checked',
      cl_resv: 'Appt Letter', cl_list: 'Checklist', cl_docs: 'Extra Doc Scan', cl_extra: 'Additional VAS',
    },
    ko: {
      app_title: '대기 번호', admin_title: '관리자', lang_select: '언어',
      lang_en: 'English', lang_ko: '한국어',
      reconnecting: '연결이 끊어졌습니다. 다시 연결 중…', connecting: '연결 중…',
      live: 'LIVE', offline_badge: 'OFFLINE',
      pick_title: '서비스를 선택하세요', pick_sub: '선택하시면 대기 번호가 발급됩니다.',
      country_SGP: '싱가포르 비자', country_LBR: '라이베리아 여권', country_UAE: 'UAE 아테스테이션', country_KOR: '영사 서비스', btn_try_again: '번호 발급',
      ticket_label: '내 대기 번호', ahead_label: '앞 대기', ahead_unit: '명',
      eta_label: '예상 대기 시간', eta_prefix: '~', eta_unit: '분',
      eta_note: '과거 평균 기준으로 참고용입니다.',
      live_status: '실시간 상태', upd_now: '방금 업데이트', upd_s: '{n}초 전 업데이트', upd_m: '{n}분 전 업데이트',
      step_received: '접수 완료', step_waiting: '대기 중', step_next: '곧 순서', step_done: '완료',
      progress_label: '대기 진행률',
      hint_waiting: '주변에서 대기해 주세요. 곧 순서가 되면 알려드립니다.',
      called_title: '호출되었습니다!', called_go: '호출 되었습니다 {c}로 다시 와주세요.', called_counter: '{c}',
      moving_to_counter: '{c}로 이동해 주세요', btn_confirm: '확인',
      held_title: '번호가 보류되었습니다', held_sub: '직원이 확인 중입니다. 바로 진행하려면 아래 버튼을 눌러주세요.',
      btn_im_back: '돌아왔습니다', returned_text: '감사합니다. 잠시 후 다시 호출합니다.',
      away_title: '자리비움 중입니다', away_sub: '돌아오시면 아래 버튼을 눌러주세요.',
      btn_im_back_away: '돌아왔습니다',
      done_text: '업무가 완료되었습니다. 감사합니다!', cancelled_text: '대기 번호가 취소되었습니다.', done_next_title: '다음 업무를 위해 직원이 준 번호표를 확인해 주세요.',
      btn_new_number: '새 번호 발급',
      ios_note: 'iPhone에서는 알림이 울리지 않을 수 있습니다. 화면을 켜둔 채 자주 확인해 주세요.',
      btn_notify: '알림 설정', notify_sub: '호출 시 팝업으로 알려드립니다',
      notify_on: '알림 켜짐', notify_on_sub: '탭해서 테스트 알림 발송',
      btn_step_away: '자리비움', btn_cancel_ticket: '번호 취소',
      cancel_title: '번호를 취소하시겠습니까?', cancel_text: '취소하면 대기 순번이 사라집니다.',
      btn_keep: '대기 유지', btn_cancel_yes: '취소',
      support_title: '고객 지원', btn_call_support: '전화',
      notif_title: '순서가 되면 알림 받기',
      notif_text: '알림을 허용하면 호출 시 팝업이 표시됩니다. 이 페이지를 브라우저에 열어 두세요.',
      notif_allow: '알림 허용', notif_later: '나중에', notif_close: '닫기',
      notif_on_title: '알림이 켜져 있습니다', notif_on_text: '호출되면 팝업으로 알려드립니다.',
      notif_test: '테스트 알림', notif_test_title: '테스트 알림', notif_test_body: '알림이 정상적으로 작동합니다.',
      notif_denied_title: '알림이 차단되어 있습니다',
      notif_denied_text: '브라우저 또는 사이트 설정에서 알림을 허용한 뒤 페이지를 새로고침해 주세요.',
      notif_unsupported_title: '지원하지 않는 환경입니다',
      notif_unsupported_text: '이 브라우저는 알림을 지원하지 않습니다. iPhone의 경우 이 페이지를 홈 화면에 추가한 뒤 이용해 주세요.',
      notif_called_title: '호출되었습니다!', notif_called_body: '{c}번 카운터로 지금 와 주세요.',
      notif_soon_title: '곧 순서입니다', notif_soon_body: '다음 순서입니다. 주변에서 대기해 주세요.',
      session_expired: '대기 번호가 만료되었습니다. 새 번호를 발급받으세요.',
      qr_expired: 'QR 코드가 만료되었습니다. 오늘의 QR 코드를 다시 스캔해 주세요.',
      scan_required: '입구의 QR 코드를 스캔해 번호를 발급받으세요.',
      rate_limited: '요청이 너무 많습니다. 잠시 후 다시 시도해 주세요.',
      invalid_request: '문제가 발생했습니다. 다시 시도해 주세요.',
      login_title: '카운터 로그인', counter_label: '카운터', password_label: '비밀번호', btn_login: '로그인',
      logout: '로그아웃', login_failed: '비밀번호가 틀렸습니다.', admin_session_expired: '로그인이 만료되었습니다. 다시 로그인하세요.',
      counter_n: '{n}번 카운터', counter_switch_label: '카운터 변경', counter_overview: '카운터 현황',
      counter_status_serving: '응대 중', counter_status_idle: '응대 중인 고객 없음',
      th_received: '접수 시각', th_waited: '대기 / 응대 시간', served_label: '응대', th_status: '상태', btn_next: '다음 호출', btn_call: '호출', btn_call_again: '다시 호출', btn_hold: '보류', btn_done: '완료', btn_cancel: '취소',
      btn_return: '대기열로 복귀', btn_reject: '거절', reject_confirm: '{n} 번호를 거절하시겠습니까? 이 작업은 되돌릴 수 없습니다.', btn_force_close: '강제 종료', force_close_confirm_off: '연결이 끊긴 고객입니다. 대기열에서 제거하시겠습니까?', force_close_confirm: '현재 고객을 강제 종료하시겠습니까?',
      undo_close: '되돌리기', undo_success: '{n} 복원 완료',
      section_service: '응대 중', section_waiting: '대기 중', section_hold: '보류 중', history_list: '기록',
      empty_service: '응대 중인 고객이 없습니다.', empty_waiting: '대기 중인 고객이 없습니다.', empty_hold: '보류 중인 고객이 없습니다.', empty_history: '완료된 기록이 없습니다.',
      status_WAITING: '대기 중', status_CALLED: '호출됨', status_HELD: '보류 중', status_RETURNED: '복귀', status_DONE: '완료', status_AWAY: '자리비움', status_CANCELLED: '취소됨', status_REJECT: '거절됨', rejected_text: '요청이 거절되었습니다.',
      offline: '오프라인', waited: '대기 시간',
      toast_arrived: '{n} 도착', toast_returned: '{n} 복귀', toast_cancelled: '{n} 취소',
      err_not_logged_in: '먼저 로그인해 주세요.', err_counter_busy: '이 카운터는 이미 응대 중입니다. 완료 또는 보류 후 다시 시도하세요.', busy_notice: '{n} 응대 중입니다. 다음 호출 전에 완료 또는 보류하세요.',
      err_counter_busy_session: '이 카운터는 다른 기기에서 사용 중입니다.',
      err_no_waiting: '대기 중인 고객이 없습니다.', err_not_found: '고객을 찾을 수 없습니다.', err_wrong_counter: '다른 카운터에서 응대 중인 고객입니다.',
      err_bad_state: '현재 상태에서는 사용할 수 없는 동작입니다.',
      counter_busy: '이 카운터는 이미 다른 세션에서 사용 중입니다. 강제 로그인하시겠습니까?',
      force_logout: '다른 세션이 이 카운터를 사용해서 로그아웃되었습니다.',
      checklist_title: '체크 사항',
      reservation_check: '예약 확인증',
      checklist: '체크리스트',
      additional_docs: '서류 스캐닝 추가',
      extra_service: '서비스 추가 - 예) Priority',
      counter_name: '{name}',
      docs_no_submit: '추가로 제출할 서류가 없으면 출력된 서류 작성을 진행하지 않아도 됩니다.',
      yes: '예', no: '아니오',
      cl_resv: '예약', cl_list: '체크리스트', cl_docs: '서류추가', cl_extra: '추가 서비스구매',
    }
  };

  function detect() {
    try { var s = localStorage.getItem('ukqms_lang'); if (s && DICT[s]) return s; } catch (e) {}
    try {
      var q = new URLSearchParams(location.search).get('lang');
      if (q && DICT[q]) { try { localStorage.setItem('ukqms_lang', q); } catch (e) {} return q; }
    } catch (e) {}
    return 'en';
  }
  var lang = detect();

  function t(key, params) {
    var s = (DICT[lang] && DICT[lang][key]);
    if (s == null) s = DICT.en[key];
    if (s == null) return key;
    if (params) {
      s = s.replace(/\{(\w+)\}/g, function (m, k) { return params[k] != null ? String(params[k]) : m; });
    }
    return s;
  }
  function applyI18n(root) {
    root = root || document;
    var i, els = root.querySelectorAll('[data-i18n]');
    for (i = 0; i < els.length; i++) {
      var key = els[i].getAttribute('data-i18n');
      var paramsAttr = els[i].getAttribute('data-i18n-params');
      var params = {};
      if (paramsAttr) { try { params = JSON.parse(paramsAttr); } catch (e) {} }
      els[i].textContent = t(key, params);
    }
    var toggles = root.querySelectorAll('[data-lang-toggle]');
    for (i = 0; i < toggles.length; i++) {
      var lab = toggles[i].querySelector('[data-lang-label]') || toggles[i];
      lab.textContent = lang === 'en' ? '한국어' : 'English';
      if (!toggles[i].__bound) {
        toggles[i].__bound = true;
        toggles[i].addEventListener('click', function () {
          try { localStorage.setItem('ukqms_lang', lang === 'en' ? 'ko' : 'en'); } catch (e) {}
          location.reload();
        });
      }
    }
    var selects = root.querySelectorAll('select[data-i18n-select]');
    for (i = 0; i < selects.length; i++) {
      var opts = selects[i].querySelectorAll('option');
      for (var j = 0; j < opts.length; j++) {
        var optKey = opts[j].getAttribute('data-i18n-opt');
        if (optKey) opts[j].textContent = t('lang_' + optKey);
      }
      selects[i].value = lang;
    }
    document.documentElement.lang = lang;
  }
  window.t = t;
  window.applyI18n = applyI18n;
  window.QMS_LANG = lang;
})();