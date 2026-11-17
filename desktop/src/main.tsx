import "@fontsource-variable/inter";
import { ReducedMotionConfig } from "@animate-ui/react/utils/motion";
import React, { Suspense, lazy } from "react";
import ReactDOM from "react-dom/client";

// The shell's identify window loads this same page with ?identify=N and must not join the data pipe.
const Root = lazy(() => (new URLSearchParams(location.search).has("identify") ? import("./Identify") : import("./App")));

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <ReducedMotionConfig>
      <Suspense fallback={null}>
        <Root />
      </Suspense>
    </ReducedMotionConfig>
  </React.StrictMode>,
);
