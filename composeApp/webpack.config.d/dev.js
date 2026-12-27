if (config.devServer) Object.assign(config.devServer, { port: 1420, host: "localhost", open: !process.env.TAURI_ENV_PLATFORM });
