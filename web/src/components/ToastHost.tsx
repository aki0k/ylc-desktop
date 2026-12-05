import { Toaster, toast } from "sonner";

export type ToastKind = "info" | "ok" | "err";

export const showToast = (message: string, kind: ToastKind = "info"): void => {
  switch (kind) {
    case "err":
      toast.error(message);
      break;
    case "ok":
      toast.success(message);
      break;
    case "info":
      toast(message);
      break;
  }
};

export const ToastHost = () => (
  <Toaster
    position="bottom-right"
    richColors
    closeButton
    duration={4000}
    toastOptions={{
      style: {
        fontFamily: "var(--ylc-font)",
      },
    }}
  />
);
