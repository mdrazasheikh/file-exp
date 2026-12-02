// Optional enhancement: copy-path buttons. Pages work without JS.
document.addEventListener("click", (e) => {
  const btn = e.target.closest("button.copy");
  if (!btn) return;
  const input = document.getElementById(btn.dataset.target);
  if (!input) return;
  input.select();
  const done = () => { btn.textContent = "Copied"; setTimeout(() => (btn.textContent = "Copy path"), 1500); };
  if (navigator.clipboard) {
    navigator.clipboard.writeText(input.value).then(done, () => document.execCommand("copy") && done());
  } else if (document.execCommand("copy")) {
    done();
  }
});
