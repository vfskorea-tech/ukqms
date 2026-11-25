/* UK QMS service worker: background notifications */
self.addEventListener('install', function () { self.skipWaiting(); });
self.addEventListener('activate', function (e) { e.waitUntil(self.clients.claim()); });
self.addEventListener('push', function (e) {
  if (!e.data) return;
  var data = {};
  try { data = JSON.parse(e.data.text()); } catch (_) {}
  var title = data.title || 'UK QMS';
  var body = data.body || '';
  var tag = data.tag || 'ukqms';
  var url = data.url || self.registration.scope;
  e.waitUntil(self.registration.showNotification(title, {
    body: body, tag: tag, renotify: true, requireInteraction: true,
    data: { url: url }, vibrate: [300, 150, 300, 150, 300]
  }));
});
self.addEventListener('notificationclick', function (e) {
  e.notification.close();
  var d = e.notification.data || {};
  var url = d.url || self.registration.scope;
  e.waitUntil(self.clients.matchAll({ type: 'window', includeUncontrolled: true }).then(function (list) {
    for (var i = 0; i < list.length; i++) {
      if (url && list[i].url.indexOf(url) === 0 && 'focus' in list[i]) return list[i].focus();
    }
    return self.clients.openWindow(url);
  }));
});