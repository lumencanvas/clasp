<?xml version="1.0"?>
<!-- A station of two bays for the GOOSE gateway's tests and the
     goose_capture example: BAY1 sends its trip (a whole data object) and
     its breaker's position with its quality, BAY2 its frequency with its
     quality, each on a GOOSE control block addressed in Communication. -->
<SCL xmlns="http://www.iec.ch/61850/2003/SCL" version="2007" revision="B" release="4">
  <Header id="station"/>
  <Communication>
    <SubNetwork name="station" type="8-MMS">
      <ConnectedAP iedName="BAY1" apName="P1">
        <GSE ldInst="LD0" cbName="gcbTrip">
          <Address>
            <P type="MAC-Address">01-0C-CD-01-00-01</P>
            <P type="APPID">0001</P>
            <P type="VLAN-ID">000</P>
            <P type="VLAN-PRIORITY">4</P>
          </Address>
          <MinTime unit="s" multiplier="m">4</MinTime>
          <MaxTime unit="s" multiplier="m">1000</MaxTime>
        </GSE>
      </ConnectedAP>
      <ConnectedAP iedName="BAY2" apName="P1">
        <GSE ldInst="LD0" cbName="gcbMeas">
          <Address>
            <P type="MAC-Address">01-0C-CD-01-00-02</P>
            <P type="APPID">0002</P>
          </Address>
        </GSE>
      </ConnectedAP>
    </SubNetwork>
  </Communication>
  <IED name="BAY1"><AccessPoint name="P1"><Server><LDevice inst="LD0">
    <LN0 lnClass="LLN0" inst="" lnType="LLN0_T">
      <DataSet name="dsTrip">
        <FCDA ldInst="LD0" lnClass="PTRC" lnInst="1" doName="Tr" fc="ST"/>
        <FCDA ldInst="LD0" lnClass="XCBR" lnInst="1" doName="Pos" daName="stVal" fc="ST"/>
        <FCDA ldInst="LD0" lnClass="XCBR" lnInst="1" doName="Pos" daName="q" fc="ST"/>
      </DataSet>
      <GSEControl name="gcbTrip" datSet="dsTrip" confRev="1" appID="BAY1Trip"/>
    </LN0>
    <LN lnClass="PTRC" inst="1" prefix="" lnType="PTRC_T"/>
    <LN lnClass="XCBR" inst="1" prefix="" lnType="XCBR_T"/>
  </LDevice></Server></AccessPoint></IED>
  <IED name="BAY2"><AccessPoint name="P1"><Server><LDevice inst="LD0">
    <LN0 lnClass="LLN0" inst="" lnType="LLN0_T">
      <DataSet name="dsMeas">
        <FCDA ldInst="LD0" lnClass="MMXU" lnInst="1" doName="Hz" daName="mag" fc="MX"/>
        <FCDA ldInst="LD0" lnClass="MMXU" lnInst="1" doName="Hz" daName="q" fc="MX"/>
      </DataSet>
      <GSEControl name="gcbMeas" datSet="dsMeas" confRev="3" appID="BAY2Meas"/>
    </LN0>
    <LN lnClass="MMXU" inst="1" prefix="" lnType="MMXU_T"/>
  </LDevice></Server></AccessPoint></IED>
  <DataTypeTemplates>
    <LNodeType id="LLN0_T" lnClass="LLN0"><DO name="Mod" type="INC_T"/></LNodeType>
    <LNodeType id="MMXU_T" lnClass="MMXU"><DO name="Hz" type="MV_T"/></LNodeType>
    <LNodeType id="PTRC_T" lnClass="PTRC"><DO name="Tr" type="ACT_T"/></LNodeType>
    <LNodeType id="XCBR_T" lnClass="XCBR"><DO name="Pos" type="DPS_T"/></LNodeType>
    <DOType id="INC_T" cdc="INC">
      <DA name="stVal" fc="ST" bType="Enum" type="Mod_E"/>
      <DA name="q" fc="ST" bType="Quality"/>
      <DA name="t" fc="ST" bType="Timestamp"/>
    </DOType>
    <DOType id="MV_T" cdc="MV">
      <DA name="mag" fc="MX" bType="Struct" type="AnalogueValue_T"/>
      <DA name="q" fc="MX" bType="Quality"/>
      <DA name="t" fc="MX" bType="Timestamp"/>
      <DA name="units" fc="CF" bType="Struct" type="Unit_T"/>
    </DOType>
    <DOType id="ACT_T" cdc="ACT">
      <DA name="general" fc="ST" bType="BOOLEAN"/>
      <DA name="q" fc="ST" bType="Quality"/>
      <DA name="t" fc="ST" bType="Timestamp"/>
    </DOType>
    <DOType id="DPS_T" cdc="DPS">
      <DA name="stVal" fc="ST" bType="Dbpos"/>
      <DA name="q" fc="ST" bType="Quality"/>
      <DA name="t" fc="ST" bType="Timestamp"/>
    </DOType>
    <DAType id="AnalogueValue_T"><BDA name="f" bType="FLOAT32"/></DAType>
    <DAType id="Unit_T">
      <BDA name="SIUnit" bType="Enum" type="SIUnit_E"><Val>Hz</Val></BDA>
    </DAType>
    <EnumType id="Mod_E"><EnumVal ord="1">on</EnumVal><EnumVal ord="5">off</EnumVal></EnumType>
    <EnumType id="SIUnit_E"><EnumVal ord="33">Hz</EnumVal></EnumType>
  </DataTypeTemplates>
</SCL>
