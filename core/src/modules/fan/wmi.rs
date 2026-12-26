//! The only door to the BIOS's `ASUSManagement` WMI class (`root\wmi`). That class can also write I/O
//! ports, PCI, MSRs, passwords and the boot order, so a call is only possible with a [`Method`], and a
//! `Method` only exists for the names in [`READ_METHODS`].
//!
//! `windows-sys` has no COM interfaces, so this uses `windows`, already in the tree through `sysinfo`.

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    CoSetProxyBlanket, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Variant::{VARIANT, VT_BSTR, VT_EMPTY, VT_NULL};
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, IWbemServices, WBEM_E_ACCESS_DENIED, WBEM_E_INVALID_CLASS,
    WBEM_E_NOT_FOUND, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_GENERIC_FLAG_TYPE,
    WBEM_INFINITE, WbemLocator,
};
use windows::core::{BSTR, HSTRING};

pub const GET_FAN_POLICY: &str = "GetFanPolicy";
pub const GET_FAN_CURVE: &str = "GetManualFanCurve";
/// Every method SysVane can call. Never add one that changes anything.
pub const READ_METHODS: [&str; 2] = [GET_FAN_POLICY, GET_FAN_CURVE];

const CLASS: &str = "ASUSManagement";

/// An allowed method name. The field is private: `new` is the only way to get one.
#[derive(Clone, Copy, Debug)]
pub struct Method(&'static str);

impl Method {
    pub fn new(name: &str) -> Option<Self> {
        READ_METHODS.into_iter().find(|m| *m == name).map(Self)
    }

    pub fn name(self) -> &'static str {
        self.0
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Arg<'a> {
    Byte(u8),
    Text(&'a str),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Num(u32),
    Text(String),
}

#[derive(Debug, PartialEq)]
pub enum WmiError {
    /// This BIOS has no `ASUSManagement` class or instance.
    Absent,
    /// The caller is not an administrator.
    Denied,
    /// ASUS's own fan service is using the chip, so no call was made.
    Busy,
    Failed(String),
}

pub trait Transport {
    /// Calls `method` and returns the outputs named in `out`, in that order.
    fn exec(
        &mut self,
        method: Method,
        args: &[(&str, Arg)],
        out: &[&str],
    ) -> Result<Vec<Value>, WmiError>;
}

fn wmi_error(e: windows::core::Error) -> WmiError {
    let code = e.code().0;
    if code == WBEM_E_ACCESS_DENIED.0 {
        WmiError::Denied
    } else if code == WBEM_E_NOT_FOUND.0 || code == WBEM_E_INVALID_CLASS.0 {
        WmiError::Absent
    } else {
        WmiError::Failed(format!("WMI error {code:#010x}"))
    }
}

/// The real BIOS. Any call may hang in firmware, so this lives only in the `--fan-worker` process.
pub struct Com {
    services: IWbemServices,
    class: IWbemClassObject,
    instance: BSTR,
}

impl Com {
    pub fn connect() -> Result<Self, WmiError> {
        // SAFETY: COM calls with owned, live arguments; the interfaces release themselves on drop.
        unsafe {
            // Already initialised is fine.
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let locator: IWbemLocator =
                CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).map_err(wmi_error)?;
            let empty = BSTR::new();
            let services = locator
                .ConnectServer(
                    &BSTR::from(r"root\wmi"),
                    &empty,
                    &empty,
                    &empty,
                    0,
                    &empty,
                    None,
                )
                .map_err(wmi_error)?;
            // 10 and 0: RPC_C_AUTHN_WINNT and RPC_C_AUTHZ_NONE.
            CoSetProxyBlanket(
                &services,
                10,
                0,
                None,
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None,
                EOAC_NONE,
            )
            .map_err(wmi_error)?;
            let mut class = None;
            services
                .GetObject(
                    &BSTR::from(CLASS),
                    WBEM_GENERIC_FLAG_TYPE(0),
                    None,
                    Some(&mut class),
                    None,
                )
                .map_err(wmi_error)?;
            let class = class.ok_or(WmiError::Absent)?;
            let flags =
                WBEM_GENERIC_FLAG_TYPE(WBEM_FLAG_FORWARD_ONLY.0 | WBEM_FLAG_RETURN_IMMEDIATELY.0);
            let list = services
                .CreateInstanceEnum(&BSTR::from(CLASS), flags, None)
                .map_err(wmi_error)?;
            let mut found = [None];
            let mut count = 0;
            list.Next(WBEM_INFINITE, &mut found, &mut count)
                .ok()
                .map_err(wmi_error)?;
            let object = found[0].take().ok_or(WmiError::Absent)?;
            let instance = match get(&object, "__RELPATH")? {
                Value::Text(path) => BSTR::from(path),
                Value::Num(_) => return Err(WmiError::Failed("no instance path".to_owned())),
            };
            Ok(Self {
                services,
                class,
                instance,
            })
        }
    }
}

fn get(object: &IWbemClassObject, name: &str) -> Result<Value, WmiError> {
    let mut value = VARIANT::default();
    // SAFETY: `value` is a live, empty VARIANT that frees itself.
    unsafe { object.Get(&HSTRING::from(name), 0, &mut value, None, None) }.map_err(wmi_error)?;
    value_of(&value)
}

fn value_of(value: &VARIANT) -> Result<Value, WmiError> {
    match value.vt() {
        // A string the BIOS left unset, such as `Source` of the CPU header on the real board.
        VT_NULL | VT_EMPTY => return Ok(Value::Text(String::new())),
        VT_BSTR => BSTR::try_from(value).map(|s| Value::Text(s.to_string())),
        _ => u32::try_from(value).map(Value::Num),
    }
    .map_err(wmi_error)
}

impl Transport for Com {
    fn exec(
        &mut self,
        method: Method,
        args: &[(&str, Arg)],
        out: &[&str],
    ) -> Result<Vec<Value>, WmiError> {
        // SAFETY: COM calls with owned, live arguments. `method` is one of `READ_METHODS`.
        unsafe {
            let mut signature = None;
            self.class
                .GetMethod(
                    &HSTRING::from(method.name()),
                    0,
                    &mut signature,
                    std::ptr::null_mut(),
                )
                .map_err(wmi_error)?;
            let input = signature
                .ok_or(WmiError::Absent)?
                .SpawnInstance(0)
                .map_err(wmi_error)?;
            for (name, arg) in args {
                let value = match arg {
                    Arg::Byte(b) => VARIANT::from(*b),
                    Arg::Text(t) => VARIANT::from(*t),
                };
                input
                    .Put(&HSTRING::from(*name), 0, &value, 0)
                    .map_err(wmi_error)?;
            }
            let mut output = None;
            self.services
                .ExecMethod(
                    &self.instance,
                    &BSTR::from(method.name()),
                    WBEM_GENERIC_FLAG_TYPE(0),
                    None,
                    &input,
                    Some(&mut output),
                    None,
                )
                .map_err(wmi_error)?;
            let output = output.ok_or_else(|| WmiError::Failed("no output".to_owned()))?;
            out.iter().map(|name| get(&output, name)).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unset_output_is_empty_text_not_a_failure() {
        assert_eq!(
            value_of(&VARIANT::default()).ok(),
            Some(Value::Text(String::new()))
        );
        assert_eq!(value_of(&VARIANT::from(3u32)).ok(), Some(Value::Num(3)));
    }

    #[test]
    fn only_the_three_read_methods_can_be_named() {
        for name in READ_METHODS {
            assert_eq!(Method::new(name).map(Method::name), Some(name));
        }
        for name in [
            "SetFanPolicy",
            "SetManualFanCurve",
            "asio_hw_fun22",
            "asio_hw_fun24",
            "asio_hw_fun08",
            "device_ctrl",
            "write_smbus_byte",
            "LoadDefaults",
            "SetBootOrder",
            "getfanpolicy",
            "",
        ] {
            assert!(Method::new(name).is_none(), "{name} must be refused");
        }
    }
}
