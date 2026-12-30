// Lets Tether's preview page run from a folder of files, where nothing answers at the addresses
// its own server has, and draw the device around an app that has no controls of its own. Runs before
// the page's script.
{
  const source = JSON.parse(document.getElementById('source').textContent);
  const app = /^\/(?:builds\/([0-9a-f]{64})\/)?simulator(?:\?.*)?$/;
  const local = address => {
    const match = app.exec(address);
    if (match) return !match[1] || match[1] === source.build ? 'app.html?bare' : null;
    return address === '/licenses.txt' ? 'licenses.txt' : null;
  };

  const request = window.fetch.bind(window);
  window.fetch = async (input, options) => {
    if (input === '/preview.json') return Response.json(source);
    if (typeof input === 'string' && app.test(input)) {
      return new Response(null, { status: local(input) ? 200 : 404, headers: { 'Content-Type': 'text/html' } });
    }
    return request(input, options);
  };

  const setAttribute = Element.prototype.setAttribute;
  Element.prototype.setAttribute = function (name, value) {
    const attribute = { IFRAME: 'src', A: 'href' }[this.tagName];
    setAttribute.call(this, name, (name === attribute && local(String(value))) || value);
  };
}
