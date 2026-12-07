/**
 * Enterprise Boro Thermal-Printer Access Pass Login Screen migrated pixel-faithfully
 * from `Brother-拟人吉祥物设计案-·-Boro-波拉桑/src/components/LoginPage.tsx` and integrated with
 * real Employee ID + Password directory authentication (`/api/auth/login`).
 */
import React, { type FormEvent, useEffect, useMemo, useRef, useState } from 'react';
import type {
  DaemonEndpointSettings,
  DaemonEndpointProbe,
} from '../../../shared/daemon-endpoint.js';
import type { AuthSessionInfo } from '../../../shared/ea-types.js';
import { BoroFallbackSvg } from '../../boro-3d/boroAvatarSprites.js';
import { getSystemRoleLabel } from '../../bot-config-navigation/index.js';
import { useI18n } from '../../i18n/index.js';
import { BoroPeekHead } from './boro-peek-head.js';
import {
  DEMO_EMPLOYEE_ACCOUNTS,
  MICROSOFT_SSO_ACCOUNTS,
  computeBoroPeekState,
  validateEmployeeLogin,
  type LoginAuthPhase,
  type LoginFocusedField,
  type LoginValidationErrors,
  type MicrosoftSsoAccount,
} from './login-auth.js';

import { ServerConnection, type EndpointInput } from './server-connection.js';

export interface LoginPageProps {
  endpoint: DaemonEndpointSettings | null;
  onProbeEndpoint: (input: EndpointInput) => Promise<DaemonEndpointProbe>;
  onSaveEndpoint: (input: EndpointInput) => Promise<unknown>;
  onAuthenticate: (input: {
    employee_id: string;
    password: string;
    remember_me: boolean;
  }) => Promise<AuthSessionInfo>;
  onLoginComplete: (session: AuthSessionInfo) => void;
}

const TEAR_FLECKS = [
  {
    id: 'f1',
    x: '12%',
    dx: '-16px',
    dy: '-22px',
    rotate: '-45deg',
    delay: '40ms',
    color: '#F5F3EA',
    size: 6,
  },
  {
    id: 'f2',
    x: '24%',
    dx: '-10px',
    dy: '24px',
    rotate: '38deg',
    delay: '80ms',
    color: '#0D2EA0',
    size: 4,
  },
  {
    id: 'f3',
    x: '37%',
    dx: '6px',
    dy: '-26px',
    rotate: '-70deg',
    delay: '130ms',
    color: '#F5F3EA',
    size: 5,
  },
  {
    id: 'f4',
    x: '50%',
    dx: '-4px',
    dy: '28px',
    rotate: '52deg',
    delay: '180ms',
    color: '#EAE6DB',
    size: 6,
  },
  {
    id: 'f5',
    x: '62%',
    dx: '12px',
    dy: '-20px',
    rotate: '85deg',
    delay: '220ms',
    color: '#0D2EA0',
    size: 4,
  },
  {
    id: 'f6',
    x: '74%',
    dx: '16px',
    dy: '22px',
    rotate: '-62deg',
    delay: '270ms',
    color: '#F5F3EA',
    size: 5,
  },
  {
    id: 'f7',
    x: '86%',
    dx: '20px',
    dy: '-18px',
    rotate: '42deg',
    delay: '310ms',
    color: '#EAE6DB',
    size: 6,
  },
  {
    id: 'f8',
    x: '94%',
    dx: '24px',
    dy: '16px',
    rotate: '95deg',
    delay: '350ms',
    color: '#16B378',
    size: 4,
  },
] as const;

function BrotherBlueWordmark() {
  return (
    <svg
      xmlns="http://www.w3.org/2000/svg"
      viewBox="0 0 2.65 0.64"
      aria-label="Brother"
      data-testid="printer-brand-logo"
      className="boro-login-brand-logo"
    >
      <path
        fill="#0D2EA0"
        d="M2.56486 0.138161c-0.145866,0 -0.223472,0.081811 -0.226472,0.187846 -0.0209646,-0.115362 -0.120531,-0.190693 -0.233882,-0.190693 -0.112772,-3.93701e-006 -0.209016,0.0750354 -0.23,0.189035 -0.00038189,-0.10135 -0.0795551,-0.188831 -0.18252,-0.188831 -0.0448465,0 -0.0837598,0.0172244 -0.114846,0.0472953l0 -0.147886 -0.109709 0 0 0.329335c0,0.010811 -0.000393701,0.0177953 -0.00192913,0.033811 -0.00665354,0.0684134 -0.0527087,0.102177 -0.102831,0.102177 -0.0521024,0 -0.0991378,-0.024622 -0.100551,-0.101795 -0.000240157,-0.0133268 -0.000622047,-0.0188622 -0.000622047,-0.0283268l0 -0.123299 0.170799 0 0 -0.103535 -0.170799 0 0 -0.108366 -0.111224 0 0 0.289969c-0.021122,-0.107945 -0.116224,-0.189409 -0.230417,-0.189409 -0.0735512,-3.93701e-006 -0.139193,0.0338425 -0.182244,0.0867598l0 -0.0840866 -0.012189 0c-0.143295,0 -0.220724,0.0789646 -0.226264,0.18228 -0.0210472,-0.104693 -0.107618,-0.18228 -0.217016,-0.18228 -0.0572598,0 -0.102,0.020811 -0.136969,0.0557756l0 -0.15978 -0.107362 0 0 0.277705c0,0.0205039 0.000602362,0.0398189 0.000846457,0.0583189 0.00154724,0.128484 0.0914449,0.233898 0.230709,0.233898 0.120173,0 0.207673,-0.0782087 0.229453,-0.182429l0 0.171449 0.110031 0 0 -0.21402c0,-0.00976378 0.000555118,-0.0205906 0.000862205,-0.0305906 0.00205118,-0.0652205 0.0447559,-0.104067 0.112673,-0.105205 -0.0235866,0.0365984 -0.037311,0.0801181 -0.037311,0.126898 0,0.129638 0.105106,0.234677 0.23478,0.234677 0.114193,-3.93701e-006 0.209295,-0.0814331 0.230417,-0.189382l0 0.000291339c0,0.11274 0.0905354,0.189622 0.199591,0.189622 0.0459843,-3.93701e-006 0.0865827,-0.0196929 0.117567,-0.0519134l0 0.039563 0.109709 0 0 -0.232929c5.90551e-005,-0.0055315 0.000259843,-0.01 0.000397638,-0.0142913 0.00277953,-0.0747244 0.0465827,-0.10724 0.0946929,-0.10724 0.0477047,0 0.0889646,0.0326378 0.0906181,0.106874 0.00038189,0.00644882 0.000464567,0.0107638 0.000464567,0.0180197l3.93701e-006 0.229591 0.111205 5.11811e-005 0 -0.174232c0.0209134,0.112504 0.116276,0.18513 0.230039,0.18513 0.129016,-3.93701e-006 0.201898,-0.0825709 0.221445,-0.168933l-0.107583 0c-0.00941339,0.0307047 -0.0476063,0.0778465 -0.113917,0.0778465 -0.0598071,-3.93701e-006 -0.110827,-0.0408504 -0.123724,-0.107555l0.357457 -3.93701e-006 0 0.187732 0.110035 0 0 -0.21402c0,-0.00976378 0.000562992,-0.0205906 0.000909449,-0.0305906 0.00205906,-0.0662087 0.0459646,-0.105327 0.115673,-0.105327l0.012189 0 0 -0.105 -0.012185 0zm-2.29549 0.360276c-0.0724331,0 -0.128224,-0.0566654 -0.128224,-0.128256 0,-0.0715866 0.0554291,-0.128228 0.128224,-0.128228 0.0727953,-3.93701e-006 0.128244,0.056315 0.128244,0.128228 0,0.0719173 -0.0557953,0.12826 -0.128244,0.128256zm0.650488 0c-0.0724291,0 -0.128209,-0.0566654 -0.128209,-0.128256 0,-0.0715866 0.0554291,-0.128228 0.128209,-0.128228 0.072811,-3.93701e-006 0.128244,0.056315 0.128244,0.128228 0,0.0719173 -0.0557953,0.12826 -0.128244,0.128256zm1.06576 -0.179776c0.0180866,-0.0560551 0.0647559,-0.090689 0.118894,-0.090689 0.0695866,-3.93701e-006 0.111276,0.0558268 0.119193,0.090689l-0.238087 0z"
      />
      <path
        fill="#0D2EA0"
        d="M2.52602 0.545492c0,0.030378 0.0247047,0.054626 0.0550984,0.054626 0.0304016,0 0.055126,-0.0242441 0.055126,-0.054622 3.93701e-006,-0.0304173 -0.0247244,-0.0547087 -0.055126,-0.0547087 -0.0303898,-3.93701e-006 -0.0550984,0.0242913 -0.0550984,0.0547047zm0.00719291 0c0,-0.0264291 0.0214764,-0.0479488 0.0479055,-0.0479488 0.026437,-3.93701e-006 0.047937,0.0215197 0.047937,0.0479528 0,0.0264055 -0.0215,0.0479094 -0.047937,0.0479094 -0.0264291,-3.93701e-006 -0.0479094,-0.0215 -0.0479055,-0.0479134z"
      />
      <path
        fill="#0D2EA0"
        d="M2.56471 0.519866l0.0223071 0c0.00877953,0 0.0119134,0.00409449 0.0119134,0.0115039 0,0.00742913 -0.00310236,0.012122 -0.0118819,0.012122l-0.0223386 -3.93701e-006 0 -0.023622zm0 0.0309331l0.021874 0c0.00687795,0 0.00974409,0.00426378 0.0104331,0.011748 0.000208661,0.00218898 0.000570866,0.00494488 0.000791339,0.00759843 0.000291339,0.00367323 0.000933071,0.0064685 0.00127559,0.00817717l0.00976378 -3.93701e-006 0 -0.00127165c-0.00101575,-0.00129528 -0.00190157,-0.00365354 -0.00242126,-0.00843307 -0.000232283,-0.00226378 -0.000566929,-0.00479134 -0.00084252,-0.00756693 -0.000720472,-0.00733071 -0.0031378,-0.0119291 -0.00799606,-0.0143976 0.0060315,-0.00201969 0.0103071,-0.00786614 0.0103071,-0.0165354 3.93701e-006,-0.0110512 -0.0071378,-0.0177087 -0.0205866,-0.0177087l-0.0313071 -3.93701e-006 0 0.0659173 0.00870866 0 0 -0.0275197z"
      />
    </svg>
  );
}

function MicrosoftMark() {
  return (
    <svg width="18" height="18" viewBox="0 0 21 21" fill="none" aria-hidden="true">
      <rect x="1" y="1" width="9" height="9" fill="#F25022" />
      <rect x="11" y="1" width="9" height="9" fill="#7FBA00" />
      <rect x="1" y="11" width="9" height="9" fill="#00A4EF" />
      <rect x="11" y="11" width="9" height="9" fill="#FFB900" />
    </svg>
  );
}

function ThermalTopSerratedEdge() {
  return (
    <svg
      viewBox="0 0 360 10"
      preserveAspectRatio="none"
      aria-hidden="true"
      className="boro-login-teeth-top"
    >
      <path
        d="M0,10 L0,8 L8,0 L16,8 L24,0 L32,8 L40,0 L48,8 L56,0 L64,8 L72,0 L80,8 L88,0 L96,8 L104,0 L112,8 L120,0 L128,8 L136,0 L144,8 L152,0 L160,8 L168,0 L176,8 L184,0 L192,8 L200,0 L208,8 L216,0 L224,8 L232,0 L240,8 L248,0 L256,8 L264,0 L272,8 L280,0 L288,8 L296,0 L304,8 L312,0 L320,8 L328,0 L336,8 L344,0 L352,8 L360,0 L360,10 Z"
        fill="#F3F0E6"
      />
    </svg>
  );
}

function ThermalSawtoothEdge() {
  return (
    <svg
      viewBox="0 0 360 12"
      preserveAspectRatio="none"
      aria-hidden="true"
      className="boro-login-teeth-bottom"
    >
      <path
        d="M0,0 L360,0 L360,2 L352,11 L344,2 L336,11 L328,2 L320,11 L312,2 L304,11 L296,2 L288,11 L280,2 L272,11 L264,2 L256,11 L248,2 L240,11 L232,2 L224,11 L216,2 L208,11 L200,2 L192,11 L184,2 L176,11 L168,2 L160,11 L152,2 L144,11 L136,2 L128,11 L120,2 L112,11 L104,2 L96,11 L88,2 L80,11 L72,2 L64,11 L56,2 L48,11 L40,2 L32,11 L24,2 L16,11 L8,2 L0,11 Z"
        fill="#F5F3EA"
      />
    </svg>
  );
}

function CheckGlyph() {
  return (
    <svg
      width="13"
      height="13"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2.4"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <polyline points="20 6 9 17 4 12" />
    </svg>
  );
}

function EyeGlyph({ off }: { off: boolean }) {
  return off ? (
    <svg
      width="16"
      height="16"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M17.94 17.94A10.94 10.94 0 0 1 12 20c-7 0-11-8-11-8a21.77 21.77 0 0 1 5.06-5.94" />
      <path d="M9.9 4.24A9.12 9.12 0 0 1 12 4c7 0 11 8 11 8a21.78 21.78 0 0 1-2.16 3.19" />
      <line x1="1" y1="1" x2="23" y2="23" />
    </svg>
  ) : (
    <svg
      width="16"
      height="16"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M1 12s4-8 11-8 11 8 11 8-4 8-11 8-11-8-11-8z" />
      <circle cx="12" cy="12" r="3" />
    </svg>
  );
}

function InfoGlyph() {
  return (
    <svg
      width="14"
      height="14"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.9"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      style={{ flexShrink: 0, marginTop: '1px' }}
    >
      <circle cx="12" cy="12" r="10" />
      <line x1="12" y1="16" x2="12" y2="12" />
      <line x1="12" y1="8" x2="12.01" y2="8" />
    </svg>
  );
}

function CloseGlyph() {
  return (
    <svg
      width="16"
      height="16"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.9"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <line x1="18" y1="6" x2="6" y2="18" />
      <line x1="6" y1="6" x2="18" y2="18" />
    </svg>
  );
}

export const LoginPage: React.FC<LoginPageProps> = ({
  endpoint,
  onProbeEndpoint,
  onSaveEndpoint,
  onAuthenticate,
  onLoginComplete,
}) => {
  const { t } = useI18n();
  const [serverReady, setServerReady] = useState(false);
  const showDemoAccounts = endpoint?.allowDemoAccounts ?? false;
  const [account, setAccount] = useState('');
  const [password, setPassword] = useState('');
  const [rememberMe, setRememberMe] = useState(true);
  const [showPassword, setShowPassword] = useState(false);
  const [focusedField, setFocusedField] = useState<LoginFocusedField>('none');
  const [errors, setErrors] = useState<LoginValidationErrors>({});
  const [authError, setAuthError] = useState<string | null>(null);
  const [showResetHelp, setShowResetHelp] = useState(false);
  const [authPhase, setAuthPhase] = useState<LoginAuthPhase>('idle');
  const [submittingMethod, setSubmittingMethod] = useState<'password' | 'microsoft' | null>(null);
  const [submitHovered, setSubmitHovered] = useState(false);
  const [patActive, setPatActive] = useState(false);
  const [pointerGaze, setPointerGaze] = useState({ x: -0.35, y: -0.05 });

  const [msModalOpen, setMsModalOpen] = useState(false);
  const [selectedMsAccount, setSelectedMsAccount] = useState<MicrosoftSsoAccount>(
    MICROSOFT_SSO_ACCOUNTS[0],
  );

  const patTimerRef = useRef<number | null>(null);
  const authTimersRef = useRef<number[]>([]);
  const lastPointerRef = useRef({ x: -0.35, y: -0.05 });

  const peekState = useMemo(
    () =>
      computeBoroPeekState({
        focusedField,
        showPassword,
        accountLength: account.length,
        authPhase,
        patActive,
      }),
    [focusedField, showPassword, account.length, authPhase, patActive],
  );

  const isBusy = authPhase !== 'idle';

  useEffect(() => {
    setPassword('');
    setAuthError(null);
    setShowResetHelp(false);
  }, [endpoint?.daemonUrl]);
  const isTearingOrDetached = authPhase === 'tearing' || authPhase === 'detached';
  const isVerifiedVisual =
    authPhase === 'stamped' || authPhase === 'tearing' || authPhase === 'detached';

  const effectiveGazeX =
    focusedField === 'none' && authPhase === 'idle' && !patActive ? pointerGaze.x : peekState.gazeX;
  const effectiveGazeY =
    focusedField === 'none' && authPhase === 'idle' && !patActive ? pointerGaze.y : peekState.gazeY;

  useEffect(() => {
    const onPointerMove = (e: PointerEvent) => {
      if (window.innerWidth <= 0 || window.innerHeight <= 0) return;
      const nx = Math.max(-0.55, Math.min(0.45, (e.clientX / window.innerWidth) * 2 - 1.1));
      const ny = Math.max(-0.35, Math.min(0.35, -((e.clientY / window.innerHeight) * 2 - 1)));
      if (
        Math.abs(nx - lastPointerRef.current.x) > 0.05 ||
        Math.abs(ny - lastPointerRef.current.y) > 0.05
      ) {
        lastPointerRef.current = { x: nx, y: ny };
        setPointerGaze({ x: nx, y: ny });
      }
    };
    window.addEventListener('pointermove', onPointerMove, { passive: true });
    return () => window.removeEventListener('pointermove', onPointerMove);
  }, []);

  useEffect(() => {
    if (!msModalOpen) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && !isBusy) {
        setMsModalOpen(false);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [msModalOpen, isBusy]);

  useEffect(() => {
    return () => {
      if (patTimerRef.current !== null) {
        window.clearTimeout(patTimerRef.current);
      }
      authTimersRef.current.forEach((id) => window.clearTimeout(id));
      authTimersRef.current = [];
    };
  }, []);

  const handlePatBoro = () => {
    setPatActive(true);
    if (patTimerRef.current !== null) {
      window.clearTimeout(patTimerRef.current);
    }
    patTimerRef.current = window.setTimeout(() => {
      setPatActive(false);
      patTimerRef.current = null;
    }, 1100);
  };

  const runTearOffAndComplete = (method: 'password' | 'microsoft', session: AuthSessionInfo) => {
    authTimersRef.current.forEach((id) => window.clearTimeout(id));
    authTimersRef.current = [];

    const scheduleTimer = (fn: () => void, ms: number) => {
      const id = window.setTimeout(fn, ms);
      authTimersRef.current.push(id);
    };

    const reduceMotion = window.matchMedia?.('(prefers-reduced-motion: reduce)').matches;
    if (reduceMotion) {
      setMsModalOpen(false);
      setSubmittingMethod(method);
      setAuthPhase('stamped');
      scheduleTimer(() => {
        setAuthPhase('idle');
        setSubmittingMethod(null);
        onLoginComplete(session);
      }, 280);
      return;
    }

    // Beat 1: Stamped (close Microsoft modal if open so user watches the tear-off)
    scheduleTimer(() => {
      setMsModalOpen(false);
      setAuthPhase('stamped');

      // Beat 2: Tearing (diagonal peel + cutter beam + micro flecks)
      scheduleTimer(() => {
        setAuthPhase('tearing');

        // Beat 3: Detached (ticket flips away & top stub retracts into printer)
        scheduleTimer(() => {
          setAuthPhase('detached');

          scheduleTimer(() => {
            setAuthPhase('idle');
            setSubmittingMethod(null);
            onLoginComplete(session);
          }, 500);
        }, 420);
      }, 320);
    }, 260);
  };

  const performAuthentication = async (
    method: 'password' | 'microsoft',
    employeeId: string,
    pwd: string,
  ) => {
    setAuthError(null);
    setSubmittingMethod(method);
    setAuthPhase('submitting');
    try {
      const session = await onAuthenticate({
        employee_id: employeeId,
        password: pwd,
        remember_me: rememberMe,
      });
      runTearOffAndComplete(method, session);
    } catch (err) {
      setAuthPhase('idle');
      setSubmittingMethod(null);
      const rawMsg = err instanceof Error ? err.message : String(err);
      const cleanMsg = rawMsg.replace(/^HTTP \d+:\s*/, '').trim() || t('login.loginFailed');
      setAuthError(cleanMsg);
    }
  };

  const handlePasswordSubmit = (e: FormEvent<HTMLFormElement>) => {
    e.preventDefault();
    if (isBusy || !serverReady) return;

    const result = validateEmployeeLogin(account, password);
    if (!result.valid) {
      setErrors(result.errors);
      return;
    }

    setErrors({});
    void performAuthentication('password', account.trim(), password);
  };

  const handleMicrosoftAuthorize = (targetAccount: MicrosoftSsoAccount) => {
    if (isBusy || !serverReady || !showDemoAccounts) return;
    setSelectedMsAccount(targetAccount);
    void performAuthentication('microsoft', targetAccount.employeeId, '123456');
  };

  return (
    <div
      data-testid="fusion-login-page"
      data-boro-mood={peekState.mood}
      data-led-tone={peekState.ledTone}
      data-auth-phase={authPhase}
      className="boro-login-root boro-drafting-dot-grid"
    >
      {/* Top-right subtle tagline (matching the Brother "At your side." mark) */}
      <div className="boro-login-top-right">
        <span className="boro-login-tagline">At your side.</span>
      </div>

      {/* Centerpiece Vertical Printer Slot -> Paper Pass -> Side-Peek Boro */}
      <main className="boro-login-main">
        {/* 1. Flush Top-Edge Brother Thermal Printer Output Bezel with Centered Official Blue Wordmark */}
        <div aria-label={t('login.printerAria')} className="boro-printer-bezel">
          <BrotherBlueWordmark />

          <div className="boro-printer-slot-wrap">
            <div aria-hidden="true" className="boro-printer-hairline" />
            <div className="boro-printer-slit-row">
              <div aria-hidden="true" className="boro-printer-slit" />
              <span aria-hidden="true" className="boro-printer-led" data-tone={peekState.ledTone} />
            </div>
          </div>
        </div>

        {/* 2. Thermal Paper Emergence Assembly + Side-Peeking 3D Boro */}
        <div className="boro-paper-stage">
          {/* Desktop 3D Floating Boro Head Peeking from Upper-Right Paper Edge */}
          <div
            className="boro-peek-desktop-anchor"
            style={{
              transform: `translateX(${peekState.peekOffsetX}px) rotate(${peekState.peekRotateDeg}deg)`,
            }}
          >
            <BoroPeekHead
              mood={peekState.mood}
              gazeX={effectiveGazeX}
              gazeY={effectiveGazeY}
              onPat={handlePatBoro}
            />
          </div>

          {/* Compact Peek Avatar (< 640px fallback) */}
          <div className="boro-peek-mobile-anchor">
            <div className="boro-peek-mobile-pill">
              <BoroFallbackSvg size={52} mood={peekState.mood} />
            </div>
          </div>

          {/* Paper Track Wrapper */}
          <div
            className="boro-paper-track"
            data-overflow-visible={isTearingOrDetached ? 'true' : 'false'}
          >
            <div className="boro-paper-entrance">
              {/* Top Thermal Paper Stub */}
              <div className="boro-paper-stub" data-phase={authPhase}>
                <div aria-hidden="true" className="boro-paper-stub-shadow" />
                <div className="boro-paper-stub-spacer" />
                <div
                  aria-hidden="true"
                  className="boro-paper-perforation"
                  data-hot={submitHovered || authPhase === 'tearing' ? 'true' : 'false'}
                />
              </div>

              {/* Active Rip / Cutter Seam Effect across Perforation Line */}
              {authPhase === 'tearing' && (
                <div aria-hidden="true" className="boro-tear-fx">
                  <div className="boro-tear-beam" />
                  <span className="boro-tear-spark" />
                  {TEAR_FLECKS.map((fleck) => (
                    <span
                      key={fleck.id}
                      className="boro-tear-fleck"
                      style={
                        {
                          left: fleck.x,
                          width: `${fleck.size}px`,
                          height: `${fleck.size}px`,
                          backgroundColor: fleck.color,
                          animationDelay: fleck.delay,
                          '--dx': fleck.dx,
                          '--dy': fleck.dy,
                          '--rot': fleck.rotate,
                        } as React.CSSProperties
                      }
                    />
                  ))}
                </div>
              )}

              {/* Detachable Lower Access Pass */}
              <div className="boro-access-pass" data-phase={authPhase}>
                <div
                  className="boro-access-teeth-top-wrap"
                  data-visible={isTearingOrDetached ? 'true' : 'false'}
                >
                  <ThermalTopSerratedEdge />
                </div>

                {/* Tactile Off-White Thermal Paper Body */}
                <div className="boro-paper-body">
                  <div className="boro-paper-inner">
                    {/* Tilted BROTHER · ACCESS PASS Rubber Stamp + Verified Stamp Impact */}
                    <div className="boro-stamp-row">
                      <div className="boro-access-stamp">BROTHER · ACCESS PASS</div>

                      {isVerifiedVisual && (
                        <div className="boro-verified-wrap">
                          <span aria-hidden="true" className="boro-verified-ring" />
                          <span className="boro-verified-badge">
                            <CheckGlyph />
                            <span>{t('login.verifiedStamp')}</span>
                          </span>
                        </div>
                      )}
                    </div>

                    <h1 className="boro-login-heading">{t('login.heading')}</h1>

                    {/* Method 1: Employee ID + Password Form */}
                    <form noValidate onSubmit={handlePasswordSubmit} className="boro-login-form">
                      <div>
                        <label htmlFor="login-account" className="boro-field-label">
                          {t('login.accountLabel')}
                        </label>
                        <input
                          id="login-account"
                          name="account"
                          type="text"
                          autoComplete="username"
                          value={account}
                          onFocus={() => setFocusedField('account')}
                          onBlur={() => setFocusedField('none')}
                          onChange={(e) => {
                            setAccount(e.target.value);
                            setAuthError(null);
                            if (errors.account) {
                              setErrors((prev) => ({ ...prev, account: undefined }));
                            }
                          }}
                          placeholder={t('login.accountPlaceholder')}
                          aria-invalid={Boolean(errors.account)}
                          aria-describedby={errors.account ? 'login-account-error' : undefined}
                          disabled={isBusy}
                          className="boro-login-input"
                          data-invalid={errors.account ? 'true' : 'false'}
                        />
                        {errors.account && (
                          <p id="login-account-error" role="alert" className="boro-field-error">
                            {errors.account}
                          </p>
                        )}
                      </div>

                      <div>
                        <div className="boro-field-head">
                          <label htmlFor="login-password" className="boro-field-label">
                            {t('login.passwordLabel')}
                          </label>
                          {showDemoAccounts && (
                            <button
                              type="button"
                              onClick={() => setShowResetHelp((prev) => !prev)}
                              className="boro-help-toggle"
                            >
                              {t('login.exampleToggle')}
                            </button>
                          )}
                        </div>
                        <div className="boro-password-wrap">
                          <input
                            id="login-password"
                            name="password"
                            type={showPassword ? 'text' : 'password'}
                            autoComplete="current-password"
                            value={password}
                            onFocus={() => setFocusedField('password')}
                            onBlur={() => setFocusedField('none')}
                            onChange={(e) => {
                              setPassword(e.target.value);
                              setAuthError(null);
                              if (errors.password) {
                                setErrors((prev) => ({ ...prev, password: undefined }));
                              }
                            }}
                            placeholder={t('login.passwordPlaceholder')}
                            aria-invalid={Boolean(errors.password)}
                            aria-describedby={errors.password ? 'login-password-error' : undefined}
                            disabled={isBusy}
                            className="boro-login-input boro-login-input-pw"
                            data-invalid={errors.password ? 'true' : 'false'}
                          />
                          <button
                            type="button"
                            onMouseDown={(e) => e.preventDefault()}
                            onClick={() => setShowPassword((prev) => !prev)}
                            aria-label={
                              showPassword ? t('login.hidePassword') : t('login.showPassword')
                            }
                            className="boro-eye-btn"
                          >
                            <EyeGlyph off={showPassword} />
                          </button>
                        </div>
                        {errors.password && (
                          <p id="login-password-error" role="alert" className="boro-field-error">
                            {errors.password}
                          </p>
                        )}
                        {showDemoAccounts && showResetHelp && (
                          <div className="boro-help-box">
                            <InfoGlyph />
                            <div className="boro-help-content">
                              <p>{t('login.demoHelp')}</p>
                              <div className="boro-demo-chips">
                                {DEMO_EMPLOYEE_ACCOUNTS.map((emp) => (
                                  <button
                                    key={emp.employeeId}
                                    type="button"
                                    className="boro-demo-chip"
                                    onClick={() => {
                                      setAccount(emp.employeeId);
                                      setPassword('123456');
                                      setErrors({});
                                      setAuthError(null);
                                    }}
                                  >
                                    <strong>{emp.employeeId}</strong> · {emp.displayName} (
                                    {getSystemRoleLabel(emp.systemRole)})
                                  </button>
                                ))}
                              </div>
                            </div>
                          </div>
                        )}
                      </div>

                      {authError && (
                        <div role="alert" className="boro-auth-error-banner">
                          {authError}
                        </div>
                      )}

                      <div className="boro-remember-row">
                        <input
                          id="login-remember"
                          type="checkbox"
                          checked={rememberMe}
                          onChange={(e) => setRememberMe(e.target.checked)}
                          disabled={isBusy}
                          className="boro-remember-check"
                        />
                        <label htmlFor="login-remember" className="boro-remember-label">
                          {t('login.remember')}
                        </label>
                      </div>

                      <button
                        type="submit"
                        disabled={isBusy || !serverReady}
                        onMouseEnter={() => setSubmitHovered(true)}
                        onMouseLeave={() => setSubmitHovered(false)}
                        className="boro-submit-btn"
                      >
                        {submittingMethod === 'password' && authPhase === 'submitting' ? (
                          <>
                            <span className="boro-spinner" aria-hidden="true" />
                            <span>{t('login.submitting')}</span>
                          </>
                        ) : submittingMethod === 'password' && isVerifiedVisual ? (
                          <>
                            <CheckGlyph />
                            <span>
                              {authPhase === 'stamped' ? t('login.stamped') : t('login.tearing')}
                            </span>
                          </>
                        ) : (
                          <span>{t('login.submit')}</span>
                        )}
                      </button>
                    </form>
                  </div>

                  {showDemoAccounts && (
                    <>
                      {/* Perforated Tear-Notch Divider */}
                      <div className="boro-notch-divider">
                        <span aria-hidden="true" className="boro-notch-left" />
                        <span aria-hidden="true" className="boro-notch-line" />
                        <span aria-hidden="true" className="boro-notch-right" />
                      </div>

                      {/* Method 2: Microsoft SSO */}
                      <div className="boro-sso-wrap">
                        <button
                          type="button"
                          onClick={() => setMsModalOpen(true)}
                          disabled={isBusy || !serverReady}
                          className="boro-ms-btn"
                        >
                          <MicrosoftMark />
                          <span>{t('login.sso')}</span>
                        </button>
                      </div>
                    </>
                  )}
                </div>

                {/* Micro-Serrated Thermal Receipt Bottom Edge */}
                <ThermalSawtoothEdge />
              </div>
            </div>
          </div>
        </div>
        <ServerConnection
          endpoint={endpoint}
          disabled={isBusy}
          onProbe={onProbeEndpoint}
          onSave={onSaveEndpoint}
          onReady={setServerReady}
        />
      </main>

      {/* Bottom Minimalist Copyright */}
      <footer className="boro-login-footer">
        <p>© Brother Industries · Enterprise Agent &amp; Boro Desktop Companion</p>
      </footer>

      {/* Interactive Microsoft Entra / Account Selection Modal */}
      {showDemoAccounts && msModalOpen && (
        <div
          role="dialog"
          aria-modal="true"
          aria-label={t('login.msModalAria')}
          className="boro-ms-scrim"
          onClick={() => {
            if (!isBusy) setMsModalOpen(false);
          }}
        >
          <div className="boro-ms-dialog" onClick={(e) => e.stopPropagation()}>
            <div className="boro-ms-head">
              <div className="boro-ms-brand">
                <MicrosoftMark />
                <span>Microsoft Entra ID</span>
              </div>
              <button
                type="button"
                disabled={isBusy}
                onClick={() => setMsModalOpen(false)}
                aria-label={t('login.msClose')}
                className="boro-ms-close"
              >
                <CloseGlyph />
              </button>
            </div>

            <div className="boro-ms-body">
              <div>
                <h2>{t('login.msTitle')}</h2>
                <p>{t('login.msDesc')}</p>
              </div>

              <div className="boro-ms-list">
                {MICROSOFT_SSO_ACCOUNTS.map((msAcc) => {
                  const isSelected = selectedMsAccount.id === msAcc.id;
                  return (
                    <button
                      key={msAcc.id}
                      type="button"
                      disabled={isBusy}
                      onClick={() => setSelectedMsAccount(msAcc)}
                      className="boro-ms-account-btn"
                      data-selected={isSelected ? 'true' : 'false'}
                    >
                      <div className="boro-ms-account-meta">
                        <strong>
                          {msAcc.displayName} ({msAcc.employeeId} ·{' '}
                          {getSystemRoleLabel(msAcc.systemRole)})
                        </strong>
                        <span>{msAcc.email}</span>
                        <small>
                          {msAcc.tenantLabel} · {getSystemRoleLabel(msAcc.systemRole)}
                        </small>
                      </div>
                      <div className="boro-ms-radio" data-selected={isSelected ? 'true' : 'false'}>
                        {isSelected && <CheckGlyph />}
                      </div>
                    </button>
                  );
                })}
              </div>

              <button
                type="button"
                disabled={isBusy}
                onClick={() => handleMicrosoftAuthorize(selectedMsAccount)}
                className="boro-ms-confirm-btn"
              >
                {submittingMethod === 'microsoft' ? (
                  <>
                    <span className="boro-spinner" aria-hidden="true" />
                    <span>
                      {isVerifiedVisual ? t('login.msVerified') : t('login.msAuthorizing')}
                    </span>
                  </>
                ) : (
                  <span>{t('login.msConfirm')}</span>
                )}
              </button>
            </div>
          </div>
        </div>
      )}
    </div>
  );
};
