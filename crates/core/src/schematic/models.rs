//! Models that come with Solder, so that a new circuit simulates without downloads.
//!
//! Their numbers were chosen for Solder to match typical values in data sheets, near
//! enough to learn and to compare circuits. For exact work, include the maker's model: a
//! `.model` of the same name in the schematic replaces the one here.

use crate::spice::value;
use std::borrow::Cow;

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub name: Cow<'static, str>,
    /// Which symbols can use it: `d`, `zener`, `led`, `npn`, `pnp`, `nmos`, `pmos`, `njf`, `pjf`, `sw`, or `x` for a subcircuit.
    pub kind: &'static str,
    /// What it stands for, to choose by.
    pub note: &'static str,
    pub text: Cow<'static, str>,
}

const fn m(name: &'static str, kind: &'static str, note: &'static str, text: &'static str) -> Model {
    Model { name: Cow::Borrowed(name), kind, note, text: Cow::Borrowed(text) }
}

pub static MODELS: &[Model] = &[
    m("DIODE", "d", "Ordinary silicon diode", ".model DIODE D(IS=10f RS=0.1 CJO=1p TT=1n)"),
    m("SCHOTTKY", "d", "Schottky diode with a low voltage drop", ".model SCHOTTKY D(IS=1u N=1.05 RS=50m CJO=100p M=0.45 EG=0.69 XTI=2)"),
    m("1N4148", "d", "Small fast diode, 100 V", ".model 1N4148 D(IS=2.7n N=1.85 RS=0.6 CJO=2p VJ=0.6 M=0.35 TT=6n BV=100 IBV=5u)"),
    m("1N4007", "d", "Rectifier, 1 A, 1000 V", ".model 1N4007 D(IS=7n N=1.8 RS=40m CJO=20p TT=4u BV=1000 IBV=5u)"),
    m("1N5819", "d", "Schottky rectifier, 1 A, 40 V", ".model 1N5819 D(IS=3u N=1.05 RS=0.1 CJO=180p M=0.45 EG=0.69 XTI=2 BV=40 IBV=0.5m)"),
    m("LED_RED", "led", "Red, 1.9 V at 20 mA", ".model LED_RED D(IS=1p N=3 RS=3 CJO=20p EG=1.9)"),
    m("LED_YELLOW", "led", "Yellow, 2.0 V at 20 mA", ".model LED_YELLOW D(IS=280f N=3 RS=3 CJO=20p EG=2.1)"),
    m("LED_GREEN", "led", "Green, 2.1 V at 20 mA", ".model LED_GREEN D(IS=76f N=3 RS=3 CJO=20p EG=2.2)"),
    m("LED_BLUE", "led", "Blue, 2.9 V at 20 mA", ".model LED_BLUE D(IS=35f N=4 RS=5 CJO=20p EG=2.7)"),
    m("LED_WHITE", "led", "White, 3.0 V at 20 mA", ".model LED_WHITE D(IS=13f N=4 RS=5 CJO=20p EG=2.7)"),
    m("NPN", "npn", "Ordinary small NPN", ".model NPN NPN(IS=10f BF=200 VAF=100 CJE=10p CJC=4p TF=400p TR=50n)"),
    m("2N3904", "npn", "Small NPN, 40 V, 200 mA", ".model 2N3904 NPN(IS=7f BF=300 VAF=75 IKF=70m ISE=7f NE=1.5 RB=10 RC=1 CJE=8p CJC=3.6p TF=300p TR=240n)"),
    m("BC547", "npn", "Small NPN, 45 V, 100 mA", ".model BC547 NPN(IS=20f BF=330 VAF=70 IKF=80m ISE=20f NE=1.6 RB=10 RC=1 CJE=13p CJC=5p TF=400p TR=50n)"),
    m("PNP", "pnp", "Ordinary small PNP", ".model PNP PNP(IS=10f BF=200 VAF=60 CJE=10p CJC=5p TF=500p TR=50n)"),
    m("2N3906", "pnp", "Small PNP, 40 V, 200 mA", ".model 2N3906 PNP(IS=2f BF=200 VAF=30 IKF=80m ISE=4f NE=1.5 RB=10 RC=2 CJE=8p CJC=5p TF=250p TR=60n)"),
    m("BC557", "pnp", "Small PNP, 45 V, 100 mA", ".model BC557 PNP(IS=20f BF=290 VAF=40 IKF=80m ISE=20f NE=1.6 RB=10 RC=1 CJE=16p CJC=8p TF=600p TR=50n)"),
    m("NMOS", "nmos", "NMOS inside a chip; set W and L", ".model NMOS NMOS(VTO=0.7 KP=120u GAMMA=0.4 LAMBDA=0.02 TOX=15n CGSO=300p CGDO=300p CJ=300u CJSW=300p)"),
    m("NFET", "nmos", "Power MOSFET for 3 V to 10 V at the gate, 25 mΩ", ".model NFET VDMOS(VTO=1.8 KP=40 RD=10m RS=4m RG=2 CGS=1n CGDMAX=800p CGDMIN=80p A=1 CJO=500p IS=1p RB=10m)"),
    m("2N7002", "nmos", "Small MOSFET, 60 V, 0.2 A", ".model 2N7002 VDMOS(VTO=1.9 KP=0.3 RD=1 RS=0.3 RG=5 CGS=25p CGDMAX=30p CGDMIN=3p A=1 CJO=20p IS=100f RB=0.2)"),
    m("IRLZ44N", "nmos", "Power MOSFET, 55 V, 47 A, 22 mΩ", ".model IRLZ44N VDMOS(VTO=1.9 KP=60 RD=12m RS=4m RG=1.5 CGS=1.6n CGDMAX=1.5n CGDMIN=130p A=1 CJO=900p IS=2p RB=6m)"),
    m("PMOS", "pmos", "PMOS inside a chip; set W and L", ".model PMOS PMOS(VTO=-0.8 KP=40u GAMMA=0.5 LAMBDA=0.04 TOX=15n CGSO=300p CGDO=300p CJ=400u CJSW=300p)"),
    m("PFET", "pmos", "Power MOSFET for -3 V to -10 V at the gate, 50 mΩ", ".model PFET VDMOS(PCHAN VTO=-1.8 KP=20 RD=20m RS=8m RG=3 CGS=1n CGDMAX=800p CGDMIN=80p A=1 CJO=500p IS=1p RB=15m)"),
    m("NJF", "njf", "Small N-channel JFET", ".model NJF NJF(VTO=-2 BETA=1.3m LAMBDA=10m CGS=3p CGD=3p IS=10f)"),
    m("PJF", "pjf", "Small P-channel JFET", ".model PJF PJF(VTO=-2 BETA=1m LAMBDA=20m CGS=4p CGD=4p IS=10f)"),
    m("SWITCH", "sw", "On above 2.5 V", ".model SWITCH SW(VT=2.5 VH=0.1 RON=0.1 ROFF=100meg)"),
    m("OPAMP", "x", "Op-amp whose output reaches both supplies", "\
.subckt OPAMP inp inn vp vn out gain=100k gbw=1meg slew=1meg rout=50 top=0 low=0
Rp inp 0 1g
Rn inn 0 1g
Bin 0 p I={slew*1n}*tanh({6.2832*gbw/slew}*(v(inp)-v(inn)))
Cp p 0 1n
Rg p 0 {gain/(6.2832n*gbw)}
Blim p 0 I=1m*(uramp(v(p)-1.5*(v(vp)-v(vn)))-uramp(-v(p)-1.5*(v(vp)-v(vn))))
Bout o 0 V=(v(vp)-top+v(vn)+low)/2+(v(vp)-top-v(vn)-low)/2*tanh(2*v(p)/(v(vp)-v(vn)+1u))
Ro o out {rout}
.ends OPAMP"),
    m("OPAMP_IDEAL", "x", "Op-amp without supply pins or limits", "\
.subckt OPAMP_IDEAL inp inn out gain=1meg gbw=10meg
Rp inp 0 1t
Rn inn 0 1t
G1 0 p inp inn 1m
Rg p 0 {gain*1k}
Cp p 0 {1m/(6.2832*gbw)}
E1 out 0 p 0 1
.ends OPAMP_IDEAL"),
    m("COMPARATOR", "x", "Comparator that drives its output to either supply, or with open=1 only pulls it down", "\
.subckt COMPARATOR inp inn vp vn out delay=100n rout=50 open=0
Rp inp 0 1g
Rn inn 0 1g
Bin p 0 V=0.5+0.5*tanh(5k*(v(inp)-v(inn)))
Rd p q 1k
Cd q 0 {delay/693}
Bl out vn I=v(out,vn)/rout*(0.5-0.5*tanh(10*(v(q)-0.5)))
Bh out vp I=(1-open)*v(out,vp)/rout*(0.5+0.5*tanh(10*(v(q)-0.5)))
Ro out vn 100meg
.ends COMPARATOR"),
    m("NE555", "x", "Timer", "\
.subckt NE555 gnd trig out reset ctrl thr dis vcc
Ra vcc ctrl 5k
Rb ctrl m 5k
Rc m gnd 5k
Rt trig gnd 100meg
Rh thr gnd 100meg
Rr reset vcc 100k
Bs s 0 V=v(reset,gnd) < 0.7 ? 0 : (v(trig) < v(m) ? 1 : (v(thr) > v(ctrl) ? 0 : (v(q) > 0.5 ? 1 : 0)))
Rq s q 1k
Cq q 0 20p
Bo o gnd V=0.1+(v(vcc,gnd)-1.3)*(0.5+0.5*tanh(10*(v(q)-0.5)))
Ro o out 10
Bn n 0 V=1-v(q)
Sd dis gnd n 0 DISCHARGE
.model DISCHARGE SW(VT=0.5 VH=0.1 RON=10 ROFF=100meg)
.ends NE555"),
    m("POT", "x", "Potentiometer", "\
.subckt POT a w b r=10k pos=0.5
R1 a w {max(r*(1-pos),1m)}
R2 w b {max(r*pos,1m)}
.ends POT"),
    m("TRANSFORMER", "x", "Two coupled coils", "\
.subckt TRANSFORMER p1 p2 s1 s2 lp=10m ratio=1 k=0.999
L1 p1 p2 {lp}
L2 s1 s2 {lp/(ratio*ratio)}
K1 L1 L2 {k}
.ends TRANSFORMER"),
];

/// Finds a model by name, in any case. `Z5V1`, `Z12` and the like are Zener diodes for that voltage.
pub fn find(name: &str) -> Option<Cow<'static, Model>> {
    if let Some(m) = MODELS.iter().find(|m| m.name.eq_ignore_ascii_case(name)) {
        return Some(Cow::Borrowed(m));
    }
    let digits = name.strip_prefix(['Z', 'z'])?.replacen(['V', 'v'], ".", 1);
    let volts: f64 = digits.strip_suffix('.').unwrap_or(&digits).parse().ok().filter(|v| (1. ..=400.).contains(v))?;
    // Above 6 V, less current is usual.
    let (current, ohms) = if volts < 10. { ("5m", 5) } else { ("2m", 20) };
    Some(Cow::Owned(Model {
        name: Cow::Owned(name.to_string()),
        kind: "zener",
        note: "Zener diode",
        text: Cow::Owned(format!(".model {name} D(IS=5f RS={ohms} CJO=80p TT=50n BV={} IBV={current})", value::format(volts))),
    }))
}

/// The names to offer for a symbol that takes models of these kinds.
pub fn names(kinds: &[&str]) -> Vec<(&'static str, &'static str)> {
    let mut out: Vec<_> = MODELS.iter().filter(|m| kinds.contains(&m.kind)).map(|m| (match &m.name { Cow::Borrowed(n) => *n, Cow::Owned(_) => "" }, m.note)).collect();
    if kinds.contains(&"zener") {
        out.extend([("Z3V3", "Zener diode, 3.3 V"), ("Z5V1", "Zener diode, 5.1 V"), ("Z12V", "Zener diode, 12 V")]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::spice::parse;

    #[test]
    fn every_model_is_what_it_says() {
        for m in MODELS {
            let cards = parse::cards(&m.text, false);
            let name = if m.kind == "x" { parse::subcircuit(&cards[0].text).unwrap().name } else { parse::model(&cards[0].text).unwrap().name };
            assert_eq!(name, m.name);
            assert!(!parse::check(&format!("t\nR1 a 0 1\n{}\n", m.text)).iter().any(|p| p.severity == crate::pins::Severity::Error), "{name}: {:?}", parse::check(&m.text));
        }
        assert!(find("z5v1").unwrap().text.contains("BV=5.1 "));
        assert!(find("Z12").unwrap().text.contains("BV=12 "));
        assert!(find("2n3904").is_some());
        assert!(find("ZX").is_none() && find("Zé").is_none() && find("").is_none());
    }
}
