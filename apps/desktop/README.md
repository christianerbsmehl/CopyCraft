# CopyCraft: desktop app

In the folder `apps/desktop`, once after `npm ci`:

| Command | Purpose |
|---|---|
| `npm run tauri dev` | App for development, pages reload by themselves |
| `npm run tauri dev -- -- -- --simulate cd.toml` | The same with a simulated drive |
| `npm run check`, `npm run lint` | Types and linting |
| `npm run app` | Test build, `target/debug/copycraft-app.exe` |
| `npm run e2e` | Playwright with the test build |
| `cargo test -p copycraft-app` | Writes the types to `src/bindings` |

To try it without a drive, from the root of the repository:

```
target/release/copycraft-app.exe --simulate apps/desktop/demo/scratched.toml
```

`npm run tauri build -- --no-bundle` builds the optimized app. The test build reads damaged places about 15 times slower.
