/* Applies the saved colour theme before the first paint, so a dark page never
 * flashes white. Load it as a normal (blocking) script in <head>, before the
 * stylesheet. kit.js changes the theme later through the same storage key. */
(function () {
  try {
    var theme = localStorage.getItem('kit-theme');
    if (theme === 'light' || theme === 'dark') {
      document.documentElement.setAttribute('data-theme', theme);
    }
  } catch (_) {
    /* Storage can be blocked. The page then follows the system theme. */
  }
})();
