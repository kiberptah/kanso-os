// Run only through test_wayfire_clipboard.py in an isolated desktop.
const { app, BrowserWindow, clipboard } = require("electron");
const { createInterface } = require("node:readline");

app.whenReady().then(async () => {
  const window = new BrowserWindow({ width: 500, height: 300 });
  window.on("page-title-updated", (_, title) => {
    if (title === "copy") clipboard.writeText("button");
  });
  await window.loadURL("data:text/html," + encodeURIComponent(`
    <textarea autofocus></textarea>
    <button style="position:fixed;inset:35%" onclick="document.title='copy'">Copy</button>
  `));
  const evaluate = code => window.webContents.executeJavaScript(
    'var field = document.querySelector("textarea");' + code
  );
  for await (const command of createInterface({ input: process.stdin })) {
    switch (command) {
      case "write":
        await clipboard.writeText("pending");
        break;
      case "select":
        await evaluate('field.value = "keyboard"; field.focus(); field.select()');
        break;
      case "clear":
        await evaluate('field.value = ""; field.focus()');
        break;
      case "read":
        break;
      default:
        throw new Error(command);
    }
    console.log(JSON.stringify({
      focused: window.isFocused(),
      clipboard: await clipboard.readText(),
      field: await evaluate("field.value"),
    }));
  }
  app.quit();
}).catch(error => {
  console.error(error);
  app.exit(1);
});
