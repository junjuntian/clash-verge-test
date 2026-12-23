import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  Alert,
  Box,
  Button,
  Chip,
  CircularProgress,
  Dialog,
  DialogActions,
  DialogContent,
  DialogTitle,
  Divider,
  Typography,
  alpha,
  useTheme,
} from "@mui/material";
import {
  CancelOutlined,
  CheckCircleOutlined,
  ErrorOutlineRounded,
  HelpOutlined,
  RefreshRounded,
  WarningAmberRounded,
} from "@mui/icons-material";
import { checkIpChinaStatus } from "@/services/cmds";

interface Props {
  open: boolean;
  groupName?: string;
  currentNode?: string;
  onClose: () => void;
}

const VERDICT_META: Record<
  IIpChinaCheckResult["verdict"],
  {
    color: "success" | "warning" | "error" | "info" | "default";
    severity: "success" | "warning" | "error" | "info";
    labelKey: string;
  }
> = {
  clean: {
    color: "success",
    severity: "success",
    labelKey: "verdict.clean",
  },
  suspected: {
    color: "warning",
    severity: "warning",
    labelKey: "verdict.suspected",
  },
  hk_mo: {
    color: "warning",
    severity: "warning",
    labelKey: "verdict.hk_mo",
  },
  china: {
    color: "error",
    severity: "error",
    labelKey: "verdict.china",
  },
  unsupported: {
    color: "error",
    severity: "error",
    labelKey: "verdict.unsupported",
  },
  failed: {
    color: "info",
    severity: "info",
    labelKey: "verdict.failed",
  },
};

const renderVerdictIcon = (verdict: IIpChinaCheckResult["verdict"]) => {
  switch (verdict) {
    case "clean":
      return <CheckCircleOutlined />;
    case "suspected":
    case "hk_mo":
      return <WarningAmberRounded />;
    case "china":
    case "unsupported":
      return <CancelOutlined />;
    default:
      return <HelpOutlined />;
  }
};

export const IpChinaCheckDialog = ({
  open,
  groupName,
  currentNode,
  onClose,
}: Props) => {
  const { t } = useTranslation();
  const theme = useTheme();
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [result, setResult] = useState<IIpChinaCheckResult | null>(null);

  const runCheck = async () => {
    setLoading(true);
    setError(null);
    try {
      const res = await checkIpChinaStatus();
      setResult(res);
    } catch (err: any) {
      setError(err?.message || String(err));
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    if (open) {
      void runCheck();
    }
  }, [open]);

  const meta = result ? VERDICT_META[result.verdict] ?? VERDICT_META.failed : null;

  return (
    <Dialog open={open} onClose={onClose} maxWidth="xs" fullWidth>
      <DialogTitle
        sx={{
          display: "flex",
          alignItems: "center",
          justifyContent: "space-between",
          pb: 1,
        }}
      >
        <Typography variant="h6" sx={{ fontSize: "1.05rem", fontWeight: 700 }}>
          {t("IP China Check Title")}
        </Typography>
        {result && meta && !loading && (
          <Chip
            size="small"
            color={meta.color}
            icon={renderVerdictIcon(result.verdict)}
            label={t(meta.labelKey)}
            sx={{ fontWeight: 700 }}
          />
        )}
      </DialogTitle>

      <DialogContent dividers>
        {(groupName || currentNode) && (
          <Box
            sx={{
              mb: 1.5,
              px: 1.25,
              py: 0.75,
              borderRadius: 1.5,
              bgcolor: alpha(theme.palette.primary.main, 0.06),
            }}
          >
            <Typography variant="caption" color="text.secondary" display="block">
              {t("IP China Check Tip")}
            </Typography>
            <Typography variant="body2" sx={{ fontWeight: 600, mt: 0.25 }}>
              {groupName ? `${groupName}` : ""}
              {groupName && currentNode ? " / " : ""}
              {currentNode ? `${currentNode}` : ""}
            </Typography>
          </Box>
        )}

        {loading ? (
          <Box
            sx={{
              py: 4,
              display: "flex",
              flexDirection: "column",
              alignItems: "center",
              gap: 1.5,
            }}
          >
            <CircularProgress size={32} />
            <Typography variant="body2" color="text.secondary">
              {t("Testing IP China Status")}
            </Typography>
          </Box>
        ) : error ? (
          <Alert severity="error" icon={<ErrorOutlineRounded />}>
            {error}
          </Alert>
        ) : result && meta ? (
          <Box sx={{ display: "flex", flexDirection: "column", gap: 1.25 }}>
            <Alert severity={meta.severity} sx={{ fontWeight: 600 }}>
              {result.summary}
            </Alert>

            <Box
              sx={{
                border: `1px solid ${alpha(theme.palette.divider, 0.6)}`,
                borderRadius: 1.5,
                p: 1.25,
                display: "flex",
                flexDirection: "column",
                gap: 0.75,
              }}
            >
              <InfoRow
                label={t("Exit IP")}
                value={result.exit_ip || "--"}
                mono
              />
              <InfoRow
                label={t("Cloudflare Region")}
                value={result.exit_loc || "--"}
              />
              <Divider sx={{ borderStyle: "dashed" }} />
              <InfoRow
                label="Gemini"
                value={
                  result.gemini_region
                    ? `${result.gemini_region} (${result.gemini_status})`
                    : result.gemini_status
                }
              />
              <InfoRow
                label="YouTube"
                value={result.youtube_region || "--"}
              />
              <Divider sx={{ borderStyle: "dashed" }} />
              <InfoRow
                label={t("Check Time")}
                value={result.check_time}
              />
            </Box>
          </Box>
        ) : null}
      </DialogContent>

      <DialogActions sx={{ px: 2, py: 1.25 }}>
        <Button
          size="small"
          variant="outlined"
          disabled={loading}
          startIcon={
            <RefreshRounded
              sx={{
                animation: loading ? "spin 1s linear infinite" : "none",
                "@keyframes spin": {
                  "0%": { transform: "rotate(0deg)" },
                  "100%": { transform: "rotate(360deg)" },
                },
              }}
            />
          }
          onClick={() => void runCheck()}
        >
          {t("Retest")}
        </Button>
        <Button size="small" variant="contained" onClick={onClose}>
          {t("Close")}
        </Button>
      </DialogActions>
    </Dialog>
  );
};

const InfoRow = ({
  label,
  value,
  mono,
}: {
  label: string;
  value: string;
  mono?: boolean;
}) => (
  <Box
    sx={{
      display: "flex",
      alignItems: "center",
      justifyContent: "space-between",
      gap: 2,
    }}
  >
    <Typography variant="body2" color="text.secondary">
      {label}
    </Typography>
    <Typography
      variant="body2"
      sx={{
        fontWeight: 600,
        fontFamily: mono ? "monospace" : undefined,
        textAlign: "right",
        wordBreak: "break-all",
      }}
    >
      {value}
    </Typography>
  </Box>
);
