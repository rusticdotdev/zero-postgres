//! Common PostgreSQL wire protocol types.

use std::fmt;

use zerocopy::{FromBytes, Immutable, IntoBytes, KnownLayout, Unaligned};

/// PostgreSQL Object Identifier (OID)
#[derive(
    Clone, Copy, PartialEq, Eq, Hash, FromBytes, IntoBytes, KnownLayout, Immutable, Unaligned,
)]
#[repr(C, packed)]
pub struct Oid(u32); // u32 is in big-endian

impl Ord for Oid {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.get().cmp(&other.get())
    }
}

impl PartialOrd for Oid {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Oid {
    pub const fn new(oid: u32) -> Self {
        Self(oid.to_be())
    }

    pub const fn get(self) -> u32 {
        u32::from_be(self.0)
    }
}

impl From<u32> for Oid {
    fn from(oid: u32) -> Self {
        Self::new(oid)
    }
}

impl From<Oid> for u32 {
    fn from(oid: Oid) -> Self {
        oid.get()
    }
}

impl fmt::Debug for Oid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.get(), f)
    }
}

impl fmt::Display for Oid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.get(), f)
    }
}

/// Data format code in PostgreSQL protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u16)]
pub enum FormatCode {
    /// Text format (human-readable)
    #[default]
    Text = 0,
    /// Binary format (type-specific packed representation)
    Binary = 1,
}

impl FormatCode {
    /// Create a FormatCode from a raw u16 value.
    pub fn from_u16(value: u16) -> Self {
        match value {
            0 => FormatCode::Text,
            1 => FormatCode::Binary,
            _ => FormatCode::Text, // Default to text for unknown values
        }
    }
}

impl From<u16> for FormatCode {
    fn from(value: u16) -> Self {
        Self::from_u16(value)
    }
}

/// Transaction status indicator from ReadyForQuery message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum TransactionStatus {
    /// Idle (not in transaction block)
    #[default]
    Idle = b'I',
    /// In transaction block
    InTransaction = b'T',
    /// In failed transaction block (queries will be rejected until rollback)
    Failed = b'E',
}

impl TransactionStatus {
    /// Create a TransactionStatus from a raw byte value.
    pub fn from_byte(value: u8) -> Option<Self> {
        match value {
            b'I' => Some(TransactionStatus::Idle),
            b'T' => Some(TransactionStatus::InTransaction),
            b'E' => Some(TransactionStatus::Failed),
            _ => None,
        }
    }

    /// Returns true if currently in a transaction (either active or failed).
    pub fn in_transaction(self) -> bool {
        matches!(
            self,
            TransactionStatus::InTransaction | TransactionStatus::Failed
        )
    }

    /// Returns true if the transaction has failed.
    pub fn is_failed(self) -> bool {
        matches!(self, TransactionStatus::Failed)
    }
}

/// Well-known PostgreSQL type OIDs.
pub mod oid {
    use super::Oid;

    /// boolean, format 't'/'f'
    pub const BOOL: Oid = Oid::new(16);
    /// variable-length string, binary values escaped
    pub const BYTEA: Oid = Oid::new(17);
    /// single character
    pub const CHAR: Oid = Oid::new(18);
    /// 63-byte type for storing system identifiers
    pub const NAME: Oid = Oid::new(19);
    /// ~18 digit integer, 8-byte storage
    pub const INT8: Oid = Oid::new(20);
    /// -32 thousand to 32 thousand, 2-byte storage
    pub const INT2: Oid = Oid::new(21);
    /// array of int2, used in system tables
    pub const INT2VECTOR: Oid = Oid::new(22);
    /// -2 billion to 2 billion integer, 4-byte storage
    pub const INT4: Oid = Oid::new(23);
    /// registered procedure
    pub const REGPROC: Oid = Oid::new(24);
    /// variable-length string, no limit specified
    pub const TEXT: Oid = Oid::new(25);
    /// object identifier(oid), maximum 4 billion
    pub const OID: Oid = Oid::new(26);
    /// tuple physical location, format '(block,offset)'
    pub const TID: Oid = Oid::new(27);
    /// transaction id
    pub const XID: Oid = Oid::new(28);
    /// command identifier type, sequence in transaction id
    pub const CID: Oid = Oid::new(29);
    /// array of oids, used in system tables
    pub const OIDVECTOR: Oid = Oid::new(30);
    /// internal type for passing CollectedCommand
    pub const PG_DDL_COMMAND: Oid = Oid::new(32);
    /// pg_type system catalog
    pub const PG_TYPE: Oid = Oid::new(71);
    /// pg_attribute system catalog
    pub const PG_ATTRIBUTE: Oid = Oid::new(75);
    /// pg_proc system catalog
    pub const PG_PROC: Oid = Oid::new(81);
    /// pg_class system catalog
    pub const PG_CLASS: Oid = Oid::new(83);
    /// JSON stored as text
    pub const JSON: Oid = Oid::new(114);
    /// XML content
    pub const XML: Oid = Oid::new(142);
    /// string representing an internal node tree
    pub const PG_NODE_TREE: Oid = Oid::new(194);
    /// pseudo-type for the result of a table AM handler function
    pub const TABLE_AM_HANDLER: Oid = Oid::new(269);
    /// pseudo-type for the result of an index AM handler function
    pub const INDEX_AM_HANDLER: Oid = Oid::new(325);
    /// geometric point, format '(x,y)'
    pub const POINT: Oid = Oid::new(600);
    /// geometric line segment, format '\[point1,point2\]'
    pub const LSEG: Oid = Oid::new(601);
    /// geometric path, format '(point1,...)'
    pub const PATH: Oid = Oid::new(602);
    /// geometric box, format 'lower left point,upper right point'
    pub const BOX: Oid = Oid::new(603);
    /// geometric polygon, format '(point1,...)'
    pub const POLYGON: Oid = Oid::new(604);
    /// geometric line, formats '{A,B,C}'/'\[point1,point2\]'
    pub const LINE: Oid = Oid::new(628);
    /// network IP address/netmask, network address
    pub const CIDR: Oid = Oid::new(650);
    /// single-precision floating point number, 4-byte storage
    pub const FLOAT4: Oid = Oid::new(700);
    /// double-precision floating point number, 8-byte storage
    pub const FLOAT8: Oid = Oid::new(701);
    /// pseudo-type representing an undetermined type
    pub const UNKNOWN: Oid = Oid::new(705);
    /// geometric circle, format '<center point,radius>'
    pub const CIRCLE: Oid = Oid::new(718);
    /// XX:XX:XX:XX:XX:XX:XX:XX, MAC address
    pub const MACADDR8: Oid = Oid::new(774);
    /// monetary amounts, $d,ddd.cc
    pub const MONEY: Oid = Oid::new(790);
    /// XX:XX:XX:XX:XX:XX, MAC address
    pub const MACADDR: Oid = Oid::new(829);
    /// IP address/netmask, host address, netmask optional
    pub const INET: Oid = Oid::new(869);
    /// access control list
    pub const ACLITEM: Oid = Oid::new(1033);
    /// 'char(length)' blank-padded string, fixed storage length
    pub const BPCHAR: Oid = Oid::new(1042);
    /// 'varchar(length)' non-blank-padded string, variable storage length
    pub const VARCHAR: Oid = Oid::new(1043);
    /// date
    pub const DATE: Oid = Oid::new(1082);
    /// time of day
    pub const TIME: Oid = Oid::new(1083);
    /// date and time
    pub const TIMESTAMP: Oid = Oid::new(1114);
    /// date and time with time zone
    pub const TIMESTAMPTZ: Oid = Oid::new(1184);
    /// time interval, format 'number units ...'
    pub const INTERVAL: Oid = Oid::new(1186);
    pub const PG_DATABASE: Oid = Oid::new(1248);
    /// time of day with time zone
    pub const TIMETZ: Oid = Oid::new(1266);
    /// fixed-length bit string
    pub const BIT: Oid = Oid::new(1560);
    /// variable-length bit string
    pub const VARBIT: Oid = Oid::new(1562);
    /// 'numeric(precision, scale)' arbitrary precision number
    pub const NUMERIC: Oid = Oid::new(1700);
    /// reference to cursor (portal name)
    pub const REFCURSOR: Oid = Oid::new(1790);
    pub const PG_PARAMETER_ACL: Oid = Oid::new(2173);
    /// registered procedure (with args)
    pub const REGPROCEDURE: Oid = Oid::new(2202);
    /// registered operator
    pub const REGOPER: Oid = Oid::new(2203);
    /// registered operator (with args)
    pub const REGOPERATOR: Oid = Oid::new(2204);
    /// registered class
    pub const REGCLASS: Oid = Oid::new(2205);
    /// registered type
    pub const REGTYPE: Oid = Oid::new(2206);
    /// pseudo-type representing any composite type
    pub const RECORD: Oid = Oid::new(2249);
    /// array of records
    pub const RECORD_ARRAY: Oid = Oid::new(2287);
    /// C-style string
    pub const CSTRING: Oid = Oid::new(2275);
    /// pseudo-type representing any type
    pub const ANY: Oid = Oid::new(2276);
    /// pseudo-type representing a polymorphic array type
    pub const ANYARRAY: Oid = Oid::new(2277);
    /// pseudo-type for the result of a function with no real result
    pub const VOID: Oid = Oid::new(2278);
    /// pseudo-type for the result of a trigger function
    pub const TRIGGER: Oid = Oid::new(2279);
    /// pseudo-type for the result of a language handler function
    pub const LANGUAGE_HANDLER: Oid = Oid::new(2280);
    /// pseudo-type representing an internal data structure
    pub const INTERNAL: Oid = Oid::new(2281);
    /// pseudo-type representing a polymorphic base type
    pub const ANYELEMENT: Oid = Oid::new(2283);
    /// pseudo-type representing a polymorphic base type that is not an array
    pub const ANYNONARRAY: Oid = Oid::new(2776);
    pub const PG_AUTHID: Oid = Oid::new(2842);
    pub const PG_AUTH_MEMBERS: Oid = Oid::new(2843);
    /// UUID
    pub const UUID: Oid = Oid::new(2950);
    /// transaction snapshot
    pub const TXID_SNAPSHOT: Oid = Oid::new(2970);
    /// pseudo-type for the result of an FDW handler function
    pub const FDW_HANDLER: Oid = Oid::new(3115);
    /// PostgreSQL LSN
    pub const PG_LSN: Oid = Oid::new(3220);
    /// pseudo-type for the result of a tablesample method function
    pub const TSM_HANDLER: Oid = Oid::new(3310);
    /// multivariate ndistinct coefficients
    pub const PG_NDISTINCT: Oid = Oid::new(3361);
    /// multivariate dependencies
    pub const PG_DEPENDENCIES: Oid = Oid::new(3402);
    /// pseudo-type representing a polymorphic base type that is an enum
    pub const ANYENUM: Oid = Oid::new(3500);
    /// text representation for text search
    pub const TSVECTOR: Oid = Oid::new(3614);
    /// query representation for text search
    pub const TSQUERY: Oid = Oid::new(3615);
    /// GiST index internal text representation for text search
    pub const GTSVECTOR: Oid = Oid::new(3642);
    /// registered text search configuration
    pub const REGCONFIG: Oid = Oid::new(3734);
    /// registered text search dictionary
    pub const REGDICTIONARY: Oid = Oid::new(3769);
    /// Binary JSON
    pub const JSONB: Oid = Oid::new(3802);
    /// pseudo-type representing a range over a polymorphic base type
    pub const ANYRANGE: Oid = Oid::new(3831);
    /// pseudo-type for the result of an event trigger function
    pub const EVENT_TRIGGER: Oid = Oid::new(3838);
    /// range of integers
    pub const INT4RANGE: Oid = Oid::new(3904);
    /// range of numerics
    pub const NUMRANGE: Oid = Oid::new(3906);
    /// range of timestamps without time zone
    pub const TSRANGE: Oid = Oid::new(3908);
    /// range of timestamps with time zone
    pub const TSTZRANGE: Oid = Oid::new(3910);
    /// range of dates
    pub const DATERANGE: Oid = Oid::new(3912);
    /// range of bigints
    pub const INT8RANGE: Oid = Oid::new(3926);
    pub const PG_SHSECLABEL: Oid = Oid::new(4066);
    /// JSON path
    pub const JSONPATH: Oid = Oid::new(4072);
    /// registered namespace
    pub const REGNAMESPACE: Oid = Oid::new(4089);
    /// registered role
    pub const REGROLE: Oid = Oid::new(4096);
    /// registered collation
    pub const REGCOLLATION: Oid = Oid::new(4191);
    /// multirange of integers
    pub const INT4MULTIRANGE: Oid = Oid::new(4451);
    /// multirange of numerics
    pub const NUMMULTIRANGE: Oid = Oid::new(4532);
    /// multirange of timestamps without time zone
    pub const TSMULTIRANGE: Oid = Oid::new(4533);
    /// multirange of timestamps with time zone
    pub const TSTZMULTIRANGE: Oid = Oid::new(4534);
    /// multirange of dates
    pub const DATEMULTIRANGE: Oid = Oid::new(4535);
    /// multirange of bigints
    pub const INT8MULTIRANGE: Oid = Oid::new(4536);
    /// pseudo-type representing a polymorphic base type that is a multirange
    pub const ANYMULTIRANGE: Oid = Oid::new(4537);
    /// pseudo-type representing a multirange over a polymorphic common type
    pub const ANYCOMPATIBLEMULTIRANGE: Oid = Oid::new(4538);
    /// pseudo-type representing BRIN bloom summary
    pub const PG_BRIN_BLOOM_SUMMARY: Oid = Oid::new(4600);
    /// pseudo-type representing BRIN minmax-multi summary
    pub const PG_BRIN_MINMAX_MULTI_SUMMARY: Oid = Oid::new(4601);
    /// multivariate MCV list
    pub const PG_MCV_LIST: Oid = Oid::new(5017);
    /// transaction snapshot
    pub const PG_SNAPSHOT: Oid = Oid::new(5038);
    /// full transaction id
    pub const XID8: Oid = Oid::new(5069);
    /// pseudo-type representing a polymorphic common type
    pub const ANYCOMPATIBLE: Oid = Oid::new(5077);
    /// pseudo-type representing an array of polymorphic common type elements
    pub const ANYCOMPATIBLEARRAY: Oid = Oid::new(5078);
    /// pseudo-type representing a polymorphic common type that is not an array
    pub const ANYCOMPATIBLENONARRAY: Oid = Oid::new(5079);
    /// pseudo-type representing a range over a polymorphic common type
    pub const ANYCOMPATIBLERANGE: Oid = Oid::new(5080);
    pub const PG_SUBSCRIPTION: Oid = Oid::new(6101);
    pub const OID8: Oid = Oid::new(6437);
    /// registered database
    pub const REGDATABASE: Oid = Oid::new(6490);

    pub const XML_ARRAY: Oid = Oid::new(143);
    pub const JSON_ARRAY: Oid = Oid::new(199);
    pub const PG_TYPE_ARRAY: Oid = Oid::new(210);
    pub const PG_ATTRIBUTE_ARRAY: Oid = Oid::new(270);
    pub const XID8_ARRAY: Oid = Oid::new(271);
    pub const PG_PROC_ARRAY: Oid = Oid::new(272);
    pub const PG_CLASS_ARRAY: Oid = Oid::new(273);
    pub const LINE_ARRAY: Oid = Oid::new(629);
    pub const CIDR_ARRAY: Oid = Oid::new(651);
    pub const CIRCLE_ARRAY: Oid = Oid::new(719);
    pub const MACADDR8_ARRAY: Oid = Oid::new(775);
    pub const MONEY_ARRAY: Oid = Oid::new(791);
    pub const BOOL_ARRAY: Oid = Oid::new(1000);
    pub const BYTEA_ARRAY: Oid = Oid::new(1001);
    pub const CHAR_ARRAY: Oid = Oid::new(1002);
    pub const NAME_ARRAY: Oid = Oid::new(1003);
    pub const INT2_ARRAY: Oid = Oid::new(1005);
    pub const INT2VECTOR_ARRAY: Oid = Oid::new(1006);
    pub const INT4_ARRAY: Oid = Oid::new(1007);
    pub const REGPROC_ARRAY: Oid = Oid::new(1008);
    pub const TEXT_ARRAY: Oid = Oid::new(1009);
    pub const TID_ARRAY: Oid = Oid::new(1010);
    pub const XID_ARRAY: Oid = Oid::new(1011);
    pub const CID_ARRAY: Oid = Oid::new(1012);
    pub const OIDVECTOR_ARRAY: Oid = Oid::new(1013);
    pub const BPCHAR_ARRAY: Oid = Oid::new(1014);
    pub const VARCHAR_ARRAY: Oid = Oid::new(1015);
    pub const INT8_ARRAY: Oid = Oid::new(1016);
    pub const POINT_ARRAY: Oid = Oid::new(1017);
    pub const LSEG_ARRAY: Oid = Oid::new(1018);
    pub const PATH_ARRAY: Oid = Oid::new(1019);
    pub const BOX_ARRAY: Oid = Oid::new(1020);
    pub const FLOAT4_ARRAY: Oid = Oid::new(1021);
    pub const FLOAT8_ARRAY: Oid = Oid::new(1022);
    pub const POLYGON_ARRAY: Oid = Oid::new(1027);
    pub const OID_ARRAY: Oid = Oid::new(1028);
    pub const ACLITEM_ARRAY: Oid = Oid::new(1034);
    pub const MACADDR_ARRAY: Oid = Oid::new(1040);
    pub const INET_ARRAY: Oid = Oid::new(1041);
    pub const TIMESTAMP_ARRAY: Oid = Oid::new(1115);
    pub const DATE_ARRAY: Oid = Oid::new(1182);
    pub const TIME_ARRAY: Oid = Oid::new(1183);
    pub const TIMESTAMPTZ_ARRAY: Oid = Oid::new(1185);
    pub const INTERVAL_ARRAY: Oid = Oid::new(1187);
    pub const NUMERIC_ARRAY: Oid = Oid::new(1231);
    pub const CSTRING_ARRAY: Oid = Oid::new(1263);
    pub const TIMETZ_ARRAY: Oid = Oid::new(1270);
    pub const BIT_ARRAY: Oid = Oid::new(1561);
    pub const VARBIT_ARRAY: Oid = Oid::new(1563);
    pub const REFCURSOR_ARRAY: Oid = Oid::new(2201);
    pub const REGPROCEDURE_ARRAY: Oid = Oid::new(2207);
    pub const REGOPER_ARRAY: Oid = Oid::new(2208);
    pub const REGOPERATOR_ARRAY: Oid = Oid::new(2209);
    pub const REGCLASS_ARRAY: Oid = Oid::new(2210);
    pub const REGTYPE_ARRAY: Oid = Oid::new(2211);
    pub const TXID_SNAPSHOT_ARRAY: Oid = Oid::new(2949);
    pub const UUID_ARRAY: Oid = Oid::new(2951);
    pub const PG_LSN_ARRAY: Oid = Oid::new(3221);
    pub const TSVECTOR_ARRAY: Oid = Oid::new(3643);
    pub const GTSVECTOR_ARRAY: Oid = Oid::new(3644);
    pub const TSQUERY_ARRAY: Oid = Oid::new(3645);
    pub const REGCONFIG_ARRAY: Oid = Oid::new(3735);
    pub const REGDICTIONARY_ARRAY: Oid = Oid::new(3770);
    pub const JSONB_ARRAY: Oid = Oid::new(3807);
    pub const INT4RANGE_ARRAY: Oid = Oid::new(3905);
    pub const NUMRANGE_ARRAY: Oid = Oid::new(3907);
    pub const TSRANGE_ARRAY: Oid = Oid::new(3909);
    pub const TSTZRANGE_ARRAY: Oid = Oid::new(3911);
    pub const DATERANGE_ARRAY: Oid = Oid::new(3913);
    pub const INT8RANGE_ARRAY: Oid = Oid::new(3927);
    pub const JSONPATH_ARRAY: Oid = Oid::new(4073);
    pub const REGNAMESPACE_ARRAY: Oid = Oid::new(4090);
    pub const REGROLE_ARRAY: Oid = Oid::new(4097);
    pub const REGCOLLATION_ARRAY: Oid = Oid::new(4192);
    pub const PG_SNAPSHOT_ARRAY: Oid = Oid::new(5039);
    pub const INT4MULTIRANGE_ARRAY: Oid = Oid::new(6150);
    pub const NUMMULTIRANGE_ARRAY: Oid = Oid::new(6151);
    pub const TSMULTIRANGE_ARRAY: Oid = Oid::new(6152);
    pub const TSTZMULTIRANGE_ARRAY: Oid = Oid::new(6153);
    pub const DATEMULTIRANGE_ARRAY: Oid = Oid::new(6155);
    pub const INT8MULTIRANGE_ARRAY: Oid = Oid::new(6157);
    pub const OID8_ARRAY: Oid = Oid::new(6442);
    pub const REGDATABASE_ARRAY: Oid = Oid::new(6491);
}
