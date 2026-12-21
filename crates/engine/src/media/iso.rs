use std::{collections::BTreeMap, sync::LazyLock};

// iso-codes 4.20.1: 639-1 and their 639-2/T and /B spellings; individual
// languages and macrolanguages in 639-2 without a short code. Also accept
// common specific Chinese language subtags. Not a complete IANA registry.
const LANGUAGES: &str = "
aa:aar ab:abk af:afr ak:aka am:amh ar:ara an:arg as:asm av:ava ae:ave ay:aym
az:aze ba:bak bm:bam be:bel bn:ben bi:bis bo:bod:tib bs:bos br:bre bg:bul
ca:cat cs:ces:cze ch:cha ce:che cu:chu cv:chv kw:cor co:cos cr:cre cy:cym:wel
da:dan de:deu:ger dv:div dz:dzo el:ell:gre en:eng eo:epo et:est eu:eus:baq
ee:ewe fo:fao fa:fas:per fj:fij fi:fin fr:fra:fre fy:fry ff:ful gd:gla ga:gle
gl:glg gv:glv gn:grn gu:guj ht:hat ha:hau he:heb hz:her hi:hin ho:hmo hr:hrv
hu:hun hy:hye:arm ig:ibo io:ido ii:iii iu:iku ie:ile ia:ina id:ind ik:ipk
is:isl:ice it:ita jv:jav ja:jpn kl:kal kn:kan ks:kas ka:kat:geo kr:kau kk:kaz
km:khm ki:kik rw:kin ky:kir kv:kom kg:kon ko:kor kj:kua ku:kur lo:lao la:lat
lv:lav li:lim ln:lin lt:lit lb:ltz lu:lub lg:lug mh:mah ml:mal mr:mar
mk:mkd:mac mg:mlg mt:mlt mn:mon mi:mri:mao ms:msa:may my:mya:bur na:nau nv:nav
nr:nbl nd:nde ng:ndo ne:nep nl:nld:dut nn:nno nb:nob no:nor ny:nya oc:oci
oj:oji or:ori om:orm os:oss pa:pan pi:pli pl:pol pt:por ps:pus qu:que rm:roh
ro:ron:rum rn:run ru:rus sg:sag sa:san si:sin sk:slk:slo sl:slv se:sme sm:smo
sn:sna sd:snd so:som st:sot es:spa sq:sqi:alb sc:srd sr:srp ss:ssw su:sun
sw:swa sv:swe ty:tah ta:tam tt:tat te:tel tg:tgk tl:tgl th:tha ti:tir to:ton
tn:tsn ts:tso tk:tuk tr:tur tw:twi ug:uig uk:ukr ur:urd uz:uzb ve:ven vi:vie
vo:vol wa:wln wo:wol xh:xho yi:yid yo:yor za:zha zh:zho:chi zu:zul
ace ach ada ady afh ain akk ale alt ang anp arc arn arp arw ast awa bal ban bas bej bem bho
bik bin bla bra bua bug byn cad car ceb chb chg chk chm chn cho chp chr chy cnr cop crh csb
dak dar del den dgr din doi dsb dua dum dyu efi egy eka elx enm ewo fan fat fil fon frm fro
frr frs fur gaa gay gba gez gil gmh goh gon gor got grb grc gsw gwi hai haw hil hit hmn hsb
hup iba ilo inh jbo jpr jrb kaa kab kac kam kaw kbd kha kho kmb kok kos kpe krc krl kru kum
kut lad lah lam lez lol loz lua lui lun luo lus mad mag mai mak man mas mdf mdr men mga mic
min mnc mni moh mos mus mwl mwr myv nap nds new nia niu nog non nqo nso nwc nym nyn nyo nzi
osa ota pag pal pam pap pau peo phn pon pro raj rap rar rom rup sad sah sam sas sat scn sco
sel sga shn sid sma smj smn sms snk sog srn srr suk sus sux syc syr tem ter tet tig tiv tkl
tlh tli tmh tog tpi tsi tum tvl tyv udm uga umb vai vot wal war was xal yao yap zap zbl zen
zgh zun zza yue cmn nan";

// (canonical semantic base, bibliographic ISO 639-2 spelling, if known).
fn language_codes() -> &'static BTreeMap<&'static str, (&'static str, Option<&'static str>)> {
    static ALIASES: LazyLock<BTreeMap<&str, (&str, Option<&str>)>> = LazyLock::new(|| {
        let mut aliases = BTreeMap::new();
        for group in LANGUAGES.split_ascii_whitespace() {
            let base = group.split(':').next().unwrap();
            // These three specific Chinese subtags extend the ISO 639-2 list above.
            let bibliographic = group
                .rsplit(':')
                .next()
                .filter(|v| !matches!(*v, "cmn" | "nan" | "yue"));
            for code in group.split(':') {
                aliases.insert(code, (base, bibliographic));
            }
        }
        aliases
    });
    &ALIASES
}

#[cfg(unix)]
pub(super) fn bibliographic_code(code: &str) -> Option<&'static str> {
    language_codes().get(code.to_ascii_lowercase().as_str())?.1
}

#[cfg(unix)]
pub(super) fn bibliographic(code: &str) -> bool {
    code.len() == 3 && bibliographic_code(code).is_some_and(|b| b.eq_ignore_ascii_case(code))
}

pub(crate) fn canonical_base(code: &str) -> Option<&'static str> {
    if !(2..=3).contains(&code.len()) {
        return None;
    }
    language_codes()
        .get(code.to_ascii_lowercase().as_str())
        .map(|&(base, _)| base)
}

pub(super) fn region_subtag(s: &str) -> bool {
    (s.len() == 2 && s.bytes().all(|c| c.is_ascii_alphabetic()))
        || (s.len() == 3 && s.bytes().all(|c| c.is_ascii_digit()))
}
