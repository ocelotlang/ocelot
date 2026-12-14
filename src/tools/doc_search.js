(function () {
  var input = document.getElementById('symbol-search');
  var results = document.getElementById('search-results');
  if (!input || !results) return;
  var entries = window.OCELOT_SEARCH || [];
  var matches = [];
  var active = -1;
  var isMac = /Mac|iPhone|iPad|iPod/.test(navigator.platform || navigator.userAgent || '');
  input.placeholder = 'Search symbols (' + (isMac ? 'Cmd+K' : 'Ctrl+K') + ' or /)';

  function hide() {
    results.hidden = true;
    results.textContent = '';
    matches = [];
    active = -1;
  }

  function setActive(index) {
    if (matches.length === 0) {
      active = -1;
      return;
    }
    active = (index + matches.length) % matches.length;
    var links = results.querySelectorAll('.search-result');
    for (var i = 0; i < links.length; i++) {
      var on = i === active;
      links[i].classList.toggle('active', on);
      if (on && links[i].scrollIntoView) links[i].scrollIntoView({ block: 'nearest' });
    }
  }

  function resultLink(entry) {
    var link = document.createElement('a');
    link.className = 'search-result' + (entry.private ? ' private' : '');
    link.href = entry.slug + '.html#' + entry.anchor;
    link.setAttribute('role', 'option');
    var kind = document.createElement('span');
    kind.className = 'search-kind';
    kind.textContent = entry.short;
    var name = document.createElement('span');
    name.className = 'search-name';
    name.textContent = entry.name;
    var module = document.createElement('span');
    module.className = 'search-module';
    module.textContent = entry.module;
    link.appendChild(kind);
    link.appendChild(name);
    link.appendChild(module);
    link.addEventListener('mousedown', function (event) { event.preventDefault(); });
    return link;
  }

  function render() {
    results.textContent = '';
    if (matches.length === 0) {
      var empty = document.createElement('div');
      empty.className = 'search-empty';
      empty.textContent = 'No symbols found.';
      results.appendChild(empty);
      results.hidden = false;
      active = -1;
      return;
    }
    for (var i = 0; i < matches.length; i++) {
      results.appendChild(resultLink(matches[i]));
    }
    results.hidden = false;
    setActive(0);
  }

  function search(query) {
    var terms = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
    if (terms.length === 0) {
      hide();
      return;
    }
    var hidePrivate = document.documentElement.classList.contains('hide-private');
    matches = entries.filter(function (entry) {
      if (hidePrivate && entry.private) return false;
      var haystack = [entry.name, entry.module, entry.slug, entry.kind, entry.signature].join(' ').toLowerCase();
      return terms.every(function (term) { return haystack.indexOf(term) !== -1; });
    }).slice(0, 80);
    render();
  }

  var privateButton = document.getElementById('private-toggle');
  if (privateButton) {
    privateButton.addEventListener('click', function () {
      if (input.value.trim()) search(input.value);
      else hide();
    });
  }
  input.addEventListener('input', function () { search(input.value); });
  input.addEventListener('focus', function () { if (input.value.trim()) search(input.value); });
  input.addEventListener('keydown', function (event) {
    if (event.key === 'Escape') {
      hide();
      input.blur();
      return;
    }
    if (event.key === 'ArrowDown') {
      event.preventDefault();
      setActive(active + 1);
    } else if (event.key === 'ArrowUp') {
      event.preventDefault();
      setActive(active - 1);
    } else if (event.key === 'Enter' && active >= 0 && matches[active]) {
      event.preventDefault();
      window.location.href = matches[active].slug + '.html#' + matches[active].anchor;
    }
  });
  document.addEventListener('click', function (event) {
    if (event.target.closest && event.target.closest('.controls')) return;
    if (!results.hidden && !results.contains(event.target) && event.target !== input) hide();
  });
  document.addEventListener('keydown', function (event) {
    if ((event.ctrlKey || event.metaKey) && !event.altKey && !event.shiftKey && (event.key === 'k' || event.key === 'K')) {
      event.preventDefault();
      input.focus();
      input.select();
      if (input.value.trim()) search(input.value);
      return;
    }
    var tag = document.activeElement && document.activeElement.tagName;
    if (event.key === '/' && tag !== 'INPUT' && tag !== 'TEXTAREA') {
      event.preventDefault();
      input.focus();
      input.select();
    }
  });
})();